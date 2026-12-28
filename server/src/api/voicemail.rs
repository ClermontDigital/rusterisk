//! Messages: for administrators, for the device of the person they are for, and for whoever has a
//! link to one of them.

use std::time::Instant;

use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use serde::{Deserialize, Serialize};
use tracing::error;

use super::{
    AppState, Body, Outcome,
    access::{LinkHash, SignedIn},
    admin::existing_number,
    audio,
    credentials::AskedIfNeeded,
    error::{ApiError, Detailed},
    even_null, to_the_end,
};
use crate::{
    db::{
        Caller, ConnectionId, DbError, LinkedMessage, Message, NEARLY_FULL, Newcomer, Owner,
        Refusal, VoicemailChange, Wanted,
    },
    mail::MailTrouble,
    time::{local_day, rfc3339},
    types::{DisplayName, ExtensionNumber, MailAddress, MessageId, SecretHash},
    voicemail::{StoreError, VoicemailRules},
};

#[derive(Serialize)]
pub struct MessageView {
    id: String,
    left_at: String,
    seconds: u32,
    from: FromView,
    heard: bool,
    delete_on: String,
}

#[derive(Serialize)]
struct FromView {
    number: Option<String>,
    name: Option<String>,
}

impl MessageView {
    fn new(message: &Message, rules: &VoicemailRules) -> Self {
        Self {
            id: message.id.to_string(),
            left_at: rfc3339(message.left_at),
            seconds: message.seconds,
            from: FromView {
                number: message.from_number.as_ref().map(ToString::to_string),
                name: message.from_name.as_ref().map(ToString::to_string),
            },
            heard: message.heard,
            delete_on: local_day(message.left_at + rules.keep_for, &rules.zone),
        }
    }

    fn all(messages: &[Message], rules: &VoicemailRules) -> Vec<Self> {
        let view = |message| Self::new(message, rules);
        messages.iter().map(view).collect()
    }
}

#[derive(Serialize)]
pub struct MailboxView {
    on: bool,
    mail_to: Option<String>,
    mail_confirmed: bool,
    mail_recording: bool,
    mail_link: bool,
    nearly_full: bool,
    /// Whether administrators may play messages at this site.
    can_play: bool,
    messages: Vec<MessageView>,
}

pub async fn show(
    State(state): State<AppState>,
    Path(number): Path<String>,
) -> Result<Json<MailboxView>, ApiError> {
    let number = existing_number(&number)?;
    let (settings, messages) = state.db.voicemail(&number).await?;
    let new = messages.iter().filter(|message| !message.heard).count();
    let nearly_full = i64::try_from(new).is_ok_and(|new| new >= NEARLY_FULL);
    let rules = state.voicemail.rules();
    Ok(Json(MailboxView {
        on: settings.on,
        mail_to: settings.mail_to.map(|address| address.expose().to_owned()),
        mail_confirmed: settings.mail_confirmed,
        mail_recording: settings.mail_recording,
        mail_link: settings.mail_link,
        nearly_full,
        can_play: rules.admins_play,
        messages: MessageView::all(&messages, rules),
    }))
}

#[derive(Deserialize)]
pub struct ChangeMailbox {
    on: Option<bool>,
    /// `null` takes the address away. Without the field, it stays.
    #[serde(default, deserialize_with = "even_null")]
    mail_to: Option<Option<String>>,
    mail_recording: Option<bool>,
    mail_link: Option<bool>,
}

pub async fn change(
    State(state): State<AppState>,
    caller: Caller,
    Path(number): Path<String>,
    Body(body): Body<ChangeMailbox>,
) -> Result<Json<Outcome>, ApiError> {
    let number = existing_number(&number)?;
    let mail_to = match body.mail_to {
        Some(Some(address)) => Some(Some(MailAddress::parse(&address)?)),
        Some(None) => Some(None),
        None => None,
    };
    let change = VoicemailChange {
        on: body.on,
        mail_to,
        mail_recording: body.mail_recording,
        mail_link: body.mail_link,
    };
    let switches_on = change.on == Some(true);
    to_the_end(async move {
        state.db.change_voicemail(&caller, &number, &change).await?;
        state.mailer.look_soon();
        Ok(match switches_on {
            true => state.tell_engine_of_messages(&number).await,
            false => state.tell_engine_of(&number).await,
        })
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewPerson {
    name: String,
}

/// For an administrator, or for the connection of another system on one of its own extensions:
/// that is how a number goes from one of its people to the next. It gets only so many in a day.
pub async fn new_person(
    State(state): State<AppState>,
    caller: Caller,
    Path(number): Path<String>,
    asked: AskedIfNeeded<NewPerson>,
) -> Result<Json<Outcome>, Detailed> {
    let number = existing_number(&number)?;
    let name = DisplayName::parse(&asked.fields.name).map_err(ApiError::from)?;
    if let Some(connection) = caller.who.connection() {
        let taken = state.new_persons.take(&connection.0, Instant::now());
        taken.map_err(ApiError::too_many_requests)?;
    }
    to_the_end(async move {
        let new = Newcomer::Person {
            number: number.clone(),
            name,
        };
        asked.confirmation.let_in(&state, new).await?;
        state.mailer.look_soon();
        // The files of the person before have to go.
        state.voicemail.look_soon();
        Ok(state.tell_engine_of(&number).await)
    })
    .await
}

pub async fn test_mail(
    State(state): State<AppState>,
    Path(number): Path<String>,
) -> Result<StatusCode, ApiError> {
    let number = existing_number(&number)?;
    to_the_end(async move {
        state.mailer.send_test(&number).await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// For everyone but whoever has the message, it does not exist.
fn existing_message(id: &str) -> Result<MessageId, ApiError> {
    MessageId::parse(id).map_err(|_| ApiError::MESSAGE_NOT_FOUND)
}

fn missing(error: DbError) -> ApiError {
    match error {
        DbError::NotFound => ApiError::MESSAGE_NOT_FOUND,
        other => other.into(),
    }
}

/// Finds the recording, and puts it into the audit record that someone plays it.
async fn play(
    state: &AppState,
    caller: &Caller,
    owner: Owner<'_>,
    id: &MessageId,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    // What a recording that is being sent takes up. Before anything is written down, so that one
    // that is refused leaves no entry.
    let held = match owner {
        Owner::Connection { id, .. } => {
            let held = state.recordings.one_more(id.0);
            Some(held.ok_or(ApiError::TOO_MANY_AT_ONCE)?)
        }
        Owner::Everyone | Owner::Device(_) | Owner::Link(_) => None,
    };
    // With the address, because many people can be behind one name, and somebody else with the
    // same secret is not the same listener.
    let playing = (format!("{:?}", caller.who), caller.address, *id);
    let is_new = !state.playing.has(&playing, Instant::now());
    let place = state.db.message_place(caller, owner, id, is_new).await;
    let place = match (place, owner) {
        (Ok(place), _) => {
            if is_new {
                state.playing.remember(playing, Instant::now());
                state.counts_for_the_day(caller, true);
            }
            place
        }
        // Administrators and other systems play what is not theirs, so there is always an entry.
        (Err(error), Owner::Everyone | Owner::Connection { .. }) => return Err(missing(error)),
        // For others, a full disk is no reason not to hear a message of their own.
        (Err(error @ DbError::Sql(_)), _) if is_new => {
            error!(%error, "that someone plays a message is missing from the audit record");
            let place = state.db.message_place(caller, owner, id, false).await;
            place.map_err(missing)?
        }
        (Err(error), _) => return Err(missing(error)),
    };
    let recording = state.voicemail.open(&place).await.map_err(|error| {
        if matches!(error, StoreError::Gone) {
            // The list still has it.
            state.voicemail.look_soon();
            return ApiError::MESSAGE_NOT_FOUND;
        }
        error!(%error, "a recording cannot be played");
        ApiError::RECORDING_UNAVAILABLE
    })?;
    Ok(audio::play(recording, headers, held))
}

/// The engine is asked later. For everyone who asks, it is done now.
async fn want(
    state: &AppState,
    caller: &Caller,
    owner: Owner<'_>,
    id: &MessageId,
    wanted: Wanted,
) -> Result<StatusCode, ApiError> {
    let wants = state.db.want(caller, owner, id, wanted);
    wants.await.map_err(missing)?;
    state.voicemail.look_soon();
    Ok(StatusCode::NO_CONTENT)
}

pub async fn play_any(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let id = existing_message(&id)?;
    play(&state, &caller, Owner::Everyone, &id, &headers).await
}

pub async fn mark_any(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id = existing_message(&id)?;
    want(&state, &caller, Owner::Everyone, &id, Wanted::Heard).await
}

pub async fn delete_any(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id = existing_message(&id)?;
    want(&state, &caller, Owner::Everyone, &id, Wanted::Delete).await
}

#[derive(Serialize)]
pub struct MessagesView {
    messages: Vec<MessageView>,
}

pub async fn list_own(
    State(state): State<AppState>,
    SignedIn(device): SignedIn,
) -> Result<Json<MessagesView>, ApiError> {
    let messages = state.db.voicemail_of_device(&device).await?;
    let messages = MessageView::all(&messages, state.voicemail.rules());
    Ok(Json(MessagesView { messages }))
}

pub async fn play_own(
    State(state): State<AppState>,
    caller: Caller,
    SignedIn(device): SignedIn,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let id = existing_message(&id)?;
    play(&state, &caller, Owner::Device(&device), &id, &headers).await
}

pub async fn mark_own(
    State(state): State<AppState>,
    caller: Caller,
    SignedIn(device): SignedIn,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id = existing_message(&id)?;
    want(&state, &caller, Owner::Device(&device), &id, Wanted::Heard).await
}

pub async fn delete_own(
    State(state): State<AppState>,
    caller: Caller,
    SignedIn(device): SignedIn,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id = existing_message(&id)?;
    want(&state, &caller, Owner::Device(&device), &id, Wanted::Delete).await
}

/// The connection that asks, and the one of its own extensions that this is about. For it, an
/// extension of somebody else is not there, and one whose person has no page in a browser has no
/// messages to hear: whoever may get a ticket may listen, and nobody else.
async fn of_another_system(
    state: &AppState,
    caller: &Caller,
    number: &str,
) -> Result<(ConnectionId, ExtensionNumber), ApiError> {
    let number = existing_number(number)?;
    // Only if the route was given another rule.
    let connection = caller.who.connection().ok_or(ApiError::INTERNAL)?;
    state.db.page_of(caller, &number).await?;
    Ok((connection, number))
}

pub async fn list_elsewhere(
    State(state): State<AppState>,
    caller: Caller,
    Path(number): Path<String>,
) -> Result<Json<MessagesView>, ApiError> {
    let (id, number) = of_another_system(&state, &caller, &number).await?;
    let owner = Owner::Connection {
        id,
        number: &number,
    };
    let messages = state.db.voicemail_of(owner).await?;
    let messages = MessageView::all(&messages, state.voicemail.rules());
    Ok(Json(MessagesView { messages }))
}

pub async fn play_elsewhere(
    State(state): State<AppState>,
    caller: Caller,
    Path((number, message)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let (id, number) = of_another_system(&state, &caller, &number).await?;
    let message = existing_message(&message)?;
    let owner = Owner::Connection {
        id,
        number: &number,
    };
    play(&state, &caller, owner, &message, &headers).await
}

pub async fn mark_elsewhere(
    State(state): State<AppState>,
    caller: Caller,
    Path((number, message)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let (id, number) = of_another_system(&state, &caller, &number).await?;
    let message = existing_message(&message)?;
    let owner = Owner::Connection {
        id,
        number: &number,
    };
    want(&state, &caller, owner, &message, Wanted::Heard).await
}

pub async fn delete_elsewhere(
    State(state): State<AppState>,
    caller: Caller,
    Path((number, message)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let (id, number) = of_another_system(&state, &caller, &number).await?;
    let message = existing_message(&message)?;
    let owner = Owner::Connection {
        id,
        number: &number,
    };
    want(&state, &caller, owner, &message, Wanted::Delete).await
}

#[derive(Serialize)]
pub struct LinkView {
    extension: ExtensionName,
    message: MessageView,
    expires_at: String,
}

#[derive(Serialize)]
struct ExtensionName {
    number: String,
    name: String,
}

/// What a link leads to. A key that is not known counts as an attempt to guess one.
async fn linked(
    state: &AppState,
    caller: &Caller,
    key: &SecretHash,
) -> Result<LinkedMessage, ApiError> {
    let linked = state.db.linked_message(key, false).await;
    linked.map_err(|error| refuse_link(state, caller, error))
}

fn refuse_link(state: &AppState, caller: &Caller, error: DbError) -> ApiError {
    if matches!(error, DbError::InvalidLink) {
        let address = caller.address;
        state.link_limit.count_failure(address, Instant::now());
        state.record_refusal(Refusal::MailLink, address);
    }
    error.into()
}

pub async fn show_linked(
    State(state): State<AppState>,
    caller: Caller,
    LinkHash(key): LinkHash,
) -> Result<Json<LinkView>, ApiError> {
    let linked = linked(&state, &caller, &key).await?;
    Ok(Json(LinkView {
        extension: ExtensionName {
            number: linked.number.to_string(),
            name: linked.name.to_string(),
        },
        message: MessageView::new(&linked.message, state.voicemail.rules()),
        expires_at: rfc3339(linked.expires_at),
    }))
}

pub async fn play_linked(
    State(state): State<AppState>,
    caller: Caller,
    LinkHash(key): LinkHash,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let id = linked(&state, &caller, &key).await?.message.id;
    play(&state, &caller, Owner::Link(&key), &id, &headers).await
}

pub async fn mark_linked(
    State(state): State<AppState>,
    caller: Caller,
    LinkHash(key): LinkHash,
) -> Result<StatusCode, ApiError> {
    let id = linked(&state, &caller, &key).await?.message.id;
    want(&state, &caller, Owner::Link(&key), &id, Wanted::Heard).await
}

pub async fn renew_link(
    State(state): State<AppState>,
    caller: Caller,
    LinkHash(key): LinkHash,
) -> Result<StatusCode, ApiError> {
    // Without the end of this, the link in the mail would not work.
    to_the_end(async move {
        match state.mailer.renew(&key).await {
            Ok(()) => Ok(StatusCode::NO_CONTENT),
            Err(MailTrouble::Db(error)) => Err(refuse_link(&state, &caller, error)),
            Err(other) => Err(other.into()),
        }
    })
    .await
}

pub async fn confirm(
    State(state): State<AppState>,
    caller: Caller,
    LinkHash(key): LinkHash,
) -> Result<StatusCode, ApiError> {
    let confirmed = state.db.confirm_mail(&caller, &key).await;
    confirmed.map_err(|error| refuse_link(&state, &caller, error))?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use std::{
        sync::Arc,
        time::{Duration, SystemTime},
    };

    use axum::{
        Router,
        body::to_bytes,
        http::{
            Method, Request,
            header::{AUTHORIZATION, RANGE, RETRY_AFTER},
        },
    };
    use jiff::{Timestamp, tz::TimeZone};
    use serde_json::{Value, json};
    use sqlx::{ConnectOptions, sqlite::SqliteConnectOptions};
    use tower::ServiceExt;

    use super::*;
    use crate::{
        api::{
            routes,
            tests::{HERE, engine, service},
        },
        db::{
            Change, ConnectionSecret, Made, NewConnection, NewDevice, NewMobile, Newcomer, Rights,
            test_lines::make,
        },
        fake_engine::FakeEngine,
        mail::{
            MailTiming, Mailer, Receivers,
            fake::{FakeServer, Mood},
        },
        types::{
            ConnectionKey, DeviceName, ExtensionId, Platform, SipDigest, new_device_id,
            new_password,
        },
        voicemail::{
            DAY,
            office::{Office, Sample, ago, delete, message_id, number, recording, rules, until},
        },
    };

    const LINK: &str = "/api/v1/voicemail-link";
    const EXTENSION: &str = "/api/v1/extensions/101";

    #[derive(Debug)]
    struct Answer {
        status: u16,
        headers: HeaderMap,
        body: Vec<u8>,
    }

    impl Answer {
        fn json(&self) -> Value {
            serde_json::from_slice(&self.body).unwrap()
        }

        /// The status and the code of a refusal.
        fn refusal(&self) -> (u16, String) {
            let code = self.json()["error"]["code"].as_str().unwrap().to_owned();
            (self.status, code)
        }
    }

    struct Site {
        office: Office,
        _engine: FakeEngine,
        server: FakeServer,
        router: Router,
        extension: ExtensionId,
    }

    impl Site {
        async fn new() -> Self {
            Self::with(rules()).await
        }

        /// The extension 101, whose messages are followed and mailed.
        async fn with(rules: VoicemailRules) -> Self {
            let office = Office::with(rules).await;
            let server = FakeServer::start().await;
            let (extension, _) = office.add("101").await;
            let mailer = Arc::new(Mailer::new(
                &server.settings(),
                Some(&"https://pbx.example".parse().unwrap()),
                TimeZone::UTC,
                office.db.clone(),
                office.voicemail.clone(),
                office.mail.clone(),
                MailTiming {
                    look_every: Duration::from_millis(10),
                    try_again: Duration::from_millis(10),
                    ..MailTiming::default()
                },
            ));
            office.keep();
            tokio::spawn(mailer.clone().run(Receivers::Everyone));
            let dir = office.dir.path();
            let fake = FakeEngine::start(dir);
            let (db, voicemail) = (office.db.clone(), office.voicemail.clone());
            let engine = engine(dir, &db);
            let state = service(dir, db, engine, voicemail, mailer).await;
            Self {
                office,
                _engine: fake,
                server,
                router: routes().build(state),
                extension,
            }
        }

        async fn ask(&self, request: axum::http::request::Builder, body: &str) -> Answer {
            let request = request
                .header("Content-Type", "application/json")
                .extension(HERE)
                .body(axum::body::Body::from(body.to_owned()))
                .unwrap();
            let response = self.router.clone().oneshot(request).await.unwrap();
            let (head, body) = response.into_parts();
            Answer {
                status: head.status.as_u16(),
                headers: head.headers,
                body: to_bytes(body, usize::MAX).await.unwrap().to_vec(),
            }
        }

        async fn call(&self, method: Method, path: &str, token: &str, body: &str) -> Answer {
            let request = Request::builder().method(method).uri(path);
            let request = request.header(AUTHORIZATION, format!("Bearer {token}"));
            self.ask(request, body).await
        }

        async fn get(&self, path: &str, token: &str) -> Answer {
            self.call(Method::GET, path, token, "").await
        }

        /// Someone leaves a message. Returns its ID once it is known.
        async fn leave(&self, n: u32) -> String {
            let sample = Sample::new(ago(600) + u64::from(n), n);
            self.office.leave(self.extension, &sample);
            self.office.voicemail.look_soon();
            until(|| async {
                let messages = self.office.messages("101").await;
                let is_known = messages.iter().any(|message| message.id == sample.id);
                is_known.then_some(())
            })
            .await;
            sample.id.to_string()
        }

        /// The key in the mail with this number, counted from one.
        async fn mailed_key(&self, mail: usize, what: &str) -> String {
            until(|| async {
                let received = self.server.received();
                received.get(mail - 1).map(|mail| mail.key(what).unwrap())
            })
            .await
        }

        /// A phone of this extension, whose token is the same as the number.
        async fn pair(&self, extension: &str) {
            let (by, code) = (Caller::admin(), SecretHash::of("code"));
            let later = SystemTime::now() + DAY;
            let db = &self.office.db;
            let number = number(extension);
            let offered = db.create_pairing_code(&by, &number, &code, later);
            offered.await.unwrap();
            let username = new_device_id();
            let phone = NewMobile {
                device: NewDevice {
                    username: &username,
                    digest: &SipDigest::new(&username, &new_password()),
                },
                name: &DeviceName::parse("Phone").unwrap(),
                platform: Platform::Ios,
                token_hash: &SecretHash::of(extension),
                connection_key: ConnectionKey::generate().hash(),
            };
            db.pair(&by, &code, phone).await.unwrap();
        }

        /// The extension 101 belongs to another system that may hear its messages, and its
        /// person has a page in a browser. Returns the secret of that system.
        async fn hand_over(&self) -> String {
            let db = &self.office.db;
            let secret = ConnectionSecret::generate();
            let new = NewConnection {
                name: DisplayName::parse("Platform").unwrap(),
                rights: Rights::named(["people", "messages"]).unwrap(),
                range: None,
                networks: vec!["127.0.0.1/32".parse().unwrap()],
                secret: secret.hash(),
            };
            let added = make(db, &Change::AddConnection(Box::new(new))).await;
            let Some(Made::Connection(to)) = added.unwrap().made else {
                panic!("no connection was made");
            };
            let page = Newcomer::Browser {
                number: number("101"),
                username: new_device_id(),
            };
            let hand_over = Change::HandOver {
                extension: number("101"),
                to: Some(to),
            };
            for change in [Change::Newcomer(page), hand_over] {
                make(db, &change).await.unwrap();
            }
            secret.expose().to_owned()
        }

        /// Changes the database behind the back of the service.
        async fn sql(&self, statement: &str) {
            let path = self.office.dir.path().join("test.db");
            let options = SqliteConnectOptions::new().filename(path);
            let mut database = options.connect().await.unwrap();
            sqlx::raw_sql(statement)
                .execute(&mut database)
                .await
                .unwrap();
        }

        async fn plays_recorded(&self) -> usize {
            let record = self.office.record().await;
            record
                .iter()
                .filter(|action| *action == "play_voicemail")
                .count()
        }
    }

    #[tokio::test]
    async fn a_link_opens_its_message_and_nothing_else() {
        let site = Site::new().await;
        let settings = VoicemailChange::default();
        site.office
            .mail_to("101", "sam@office.example", settings)
            .await;
        site.leave(1).await;
        let key = site.mailed_key(1, "key").await;
        site.leave(2).await;

        let shown = site.get(LINK, &key).await;
        assert_eq!(shown.status, 200, "{shown:?}");
        let mut shown = shown.json();
        assert_eq!(
            shown["extension"],
            json!({"number": "101", "name": "Reception"})
        );
        assert!(shown["expires_at"].as_str().unwrap().ends_with('Z'));
        let message = shown["message"].as_object_mut().unwrap();
        for (field, starts_with) in [("id", "0000"), ("left_at", "20"), ("delete_on", "20")] {
            let value = message.remove(field).unwrap();
            assert!(
                value.as_str().unwrap().starts_with(starts_with),
                "{field}: {value}"
            );
        }
        assert_eq!(
            Value::from(message.clone()),
            json!({
                "seconds": 2,
                "from": {"number": "0299990000", "name": null},
                "heard": false,
            })
        );

        let audio = format!("{LINK}/audio");
        assert_eq!(site.get(&audio, &key).await.body, recording(2));
        // Neither opening it nor playing it is enough.
        assert_eq!(site.get(LINK, &key).await.json()["message"]["heard"], false);
        let heard = format!("{LINK}/heard");
        let marked = site.call(Method::PUT, &heard, &key, "").await;
        assert_eq!((marked.status, marked.body.len()), (204, 0));
        assert_eq!(site.get(LINK, &key).await.json()["message"]["heard"], true);
        // When the engine has written it down, the link still leads there.
        let folder = site.office.folder(site.extension);
        let sheet = folder.join(format!("{}.json", message_id(1)));
        until(|| async {
            let text = std::fs::read_to_string(&sheet).unwrap();
            text.contains("\"heard\":true").then_some(())
        })
        .await;
        assert_eq!(site.get(&audio, &key).await.body, recording(2));
        let others = site.office.messages("101").await;
        assert_eq!(others.iter().filter(|message| message.heard).count(), 1);

        // It is no key to anything else.
        assert_eq!(site.call(Method::DELETE, LINK, &key, "").await.status, 405);
        for path in ["/api/v1/status", "/api/v1/device/voicemail"] {
            assert_eq!(site.get(path, &key).await.status, 401, "{path}");
        }
    }

    #[tokio::test]
    async fn keys_cannot_be_guessed() {
        let site = Site::new().await;
        let settings = VoicemailChange::default();
        site.office
            .mail_to("101", "sam@office.example", settings)
            .await;
        site.leave(1).await;
        let key = site.mailed_key(1, "key").await;
        let wrong = "0".repeat(64);
        let invalid = (403, "invalid_link".to_owned());
        let routes = [
            (Method::GET, LINK.to_owned()),
            (Method::GET, format!("{LINK}/audio")),
            (Method::PUT, format!("{LINK}/heard")),
            (Method::POST, format!("{LINK}/renew")),
            (Method::POST, format!("{LINK}/confirm")),
        ];
        for (method, path) in &routes {
            let request = || Request::builder().method(method.clone()).uri(path);
            // Without a key, nobody has guessed anything.
            assert_eq!(site.ask(request(), "").await.refusal(), invalid, "{path}");
            for token in [wrong.as_str(), "admin"] {
                let answer = site.call(method.clone(), path, token, "").await;
                assert_eq!(answer.refusal(), invalid, "{method} {path} with {token}");
            }
        }
        // Those were ten. Now a right one has to wait as well, so that this says nothing.
        for token in [&wrong, &key] {
            for (method, path) in &routes {
                let answer = site.call(method.clone(), path, token, "").await;
                assert_eq!(
                    answer.refusal(),
                    (429, "too_many_attempts".into()),
                    "{path}"
                );
                assert!(answer.headers.contains_key(RETRY_AFTER));
            }
        }
        until(|| async {
            let record = site.office.record().await;
            record.contains(&"voicemail_link".to_owned()).then_some(())
        })
        .await;
    }

    #[tokio::test]
    async fn an_expired_link_only_gets_a_new_one() {
        let site = Site::new().await;
        let settings = VoicemailChange::default();
        site.office
            .mail_to("101", "sam@office.example", settings)
            .await;
        site.leave(1).await;
        let old = site.mailed_key(1, "key").await;
        let older = async |seconds: u32| {
            let set = format!("link_expires_at = link_expires_at - {seconds}");
            site.sql(&format!("UPDATE voicemail SET {set}")).await;
        };
        // It works for 7 days. This is a minute before that, and then a moment after it.
        older(7 * 86_400 - 60).await;
        assert_eq!(site.get(LINK, &old).await.status, 200);
        older(61).await;
        // However often it is used, it is no guess.
        for round in 0..4 {
            for (method, path) in [
                (Method::GET, LINK.to_owned()),
                (Method::GET, format!("{LINK}/audio")),
                (Method::PUT, format!("{LINK}/heard")),
            ] {
                let answer = site.call(method, &path, &old, "").await;
                let expired = (403, "link_expired".to_owned());
                assert_eq!(answer.refusal(), expired, "{path} in round {round}");
            }
        }
        let renew = format!("{LINK}/renew");
        assert_eq!(site.call(Method::POST, &renew, &old, "").await.status, 204);
        let new = site.mailed_key(2, "key").await;
        assert_eq!(site.get(LINK, &new).await.status, 200);
        assert_eq!(
            site.get(LINK, &old).await.refusal(),
            (403, "invalid_link".into())
        );

        // The address is somebody else's now.
        let change = r#"{"mail_to":"alex@office.example"}"#;
        let settings = format!("{EXTENSION}/voicemail");
        let changed = site.call(Method::PATCH, &settings, "admin", change).await;
        assert_eq!(changed.status, 200);
        assert_eq!(
            site.get(LINK, &new).await.refusal(),
            (403, "invalid_link".into())
        );
    }

    #[tokio::test]
    async fn an_address_gets_mail_once_its_owner_agrees() {
        let site = Site::new().await;
        let settings = format!("{EXTENSION}/voicemail");
        let test = format!("{EXTENSION}/voicemail/test-mail");
        let confirm = format!("{LINK}/confirm");
        let post = async |path: &str, token: &str| site.call(Method::POST, path, token, "").await;
        assert_eq!(
            post(&test, "admin").await.refusal(),
            (409, "no_mail_address".into())
        );

        let bad = r#"{"mail_to":"Sam <sam@office.example>"}"#;
        let refused = site.call(Method::PATCH, &settings, "admin", bad).await;
        assert_eq!(refused.status, 400);
        let change = r#"{"mail_to":"sam@office.example"}"#;
        let changed = site.call(Method::PATCH, &settings, "admin", change).await;
        assert_eq!(
            (changed.status, changed.json()),
            (200, json!({"applied": true}))
        );
        let is_confirmed = async || {
            let shown = site.get(&settings, "admin").await.json();
            assert_eq!(shown["mail_to"], "sam@office.example");
            shown["mail_confirmed"].as_bool().unwrap()
        };
        assert!(!is_confirmed().await);

        assert_eq!(post(&test, "admin").await.status, 204);
        let key = site.mailed_key(1, "confirm").await;
        // It is not a key to messages.
        assert_eq!(
            site.get(LINK, &key).await.refusal(),
            (403, "invalid_link".into())
        );
        assert!(!is_confirmed().await);
        // It works for 7 days. This is a moment after that, and then a minute before it.
        let older = async |seconds: i32| {
            let set = format!("mail_key_expires_at = mail_key_expires_at - ({seconds})");
            site.sql(&format!("UPDATE extensions SET {set}")).await;
        };
        older(7 * 86_400 + 1).await;
        assert_eq!(
            post(&confirm, &key).await.refusal(),
            (403, "link_expired".into())
        );
        assert!(!is_confirmed().await);
        older(-61).await;
        assert_eq!(post(&confirm, &key).await.status, 204);
        assert!(is_confirmed().await);
        assert_eq!(
            post(&confirm, &key).await.refusal(),
            (403, "invalid_link".into())
        );

        site.server.is(Mood::HangsUp);
        assert_eq!(
            post(&test, "admin").await.refusal(),
            (502, "mail_failed".into())
        );
        site.server.is(Mood::Good);
        let mut sent = 2;
        let refused = loop {
            let answer = post(&test, "admin").await;
            if answer.status != 204 {
                break answer;
            }
            sent += 1;
            assert!(sent <= 10);
        };
        assert_eq!(refused.refusal(), (429, "too_many_attempts".into()));
        assert!(refused.headers.contains_key(RETRY_AFTER));
        assert!(
            refused.json()["error"]["message"]
                .as_str()
                .unwrap()
                .contains("mails")
        );
    }

    #[tokio::test]
    async fn only_what_is_sent_is_changed() {
        let site = Site::new().await;
        let settings = format!("{EXTENSION}/voicemail");
        let mut expected = json!({
            "on": true, "mail_to": null, "mail_confirmed": false, "mail_recording": false,
            "mail_link": true, "nearly_full": false, "can_play": false,
            "messages": [],
        });
        assert_eq!(site.get(&settings, "admin").await.json(), expected);
        for (change, field, value) in [
            (
                r#"{"mail_to":"sam@office.example"}"#,
                "mail_to",
                json!("sam@office.example"),
            ),
            (r#"{"mail_recording":true}"#, "mail_recording", json!(true)),
            (r#"{"mail_link":false}"#, "mail_link", json!(false)),
            (r#"{"on":false}"#, "on", json!(false)),
            ("{}", "on", json!(false)),
            (r#"{"mail_to":null}"#, "mail_to", Value::Null),
        ] {
            let changed = site.call(Method::PATCH, &settings, "admin", change).await;
            assert_eq!(changed.status, 200, "{change}");
            expected[field] = value;
            assert_eq!(
                site.get(&settings, "admin").await.json(),
                expected,
                "{change}"
            );
        }
        for path in [
            "/api/v1/extensions/102/voicemail",
            "/api/v1/extensions/x/voicemail",
        ] {
            assert_eq!(
                site.get(path, "admin").await.refusal(),
                (404, "not_found".into())
            );
        }
    }

    #[tokio::test]
    async fn a_mailbox_that_is_nearly_full_is_shown_as_such() {
        let site = Site::new().await;
        for counter in 1..44 {
            let sample = Sample::new(ago(600) + u64::from(counter), counter);
            site.office.leave(site.extension, &sample);
        }
        let mut last = String::new();
        for (counter, nearly_full) in [(44, false), (45, true)] {
            last = site.leave(counter).await;
            let list = site.get("/api/v1/extensions", "admin").await.json();
            assert_eq!(list[0]["nearly_full"], nearly_full, "{counter}");
            let shown = site
                .get(&format!("{EXTENSION}/voicemail"), "admin")
                .await
                .json();
            assert_eq!(
                shown["messages"].as_array().unwrap().len(),
                counter as usize
            );
            assert_eq!(shown["nearly_full"], nearly_full, "{counter}");
        }

        // Only new messages are in the way of more.
        site.pair("101").await;
        let heard = format!("/api/v1/device/voicemail/{last}/heard");
        assert_eq!(site.call(Method::PUT, &heard, "101", "").await.status, 204);
        let list = site.get("/api/v1/extensions", "admin").await.json();
        assert_eq!(list[0]["nearly_full"], false);
        let shown = site
            .get(&format!("{EXTENSION}/voicemail"), "admin")
            .await
            .json();
        assert_eq!(shown["messages"].as_array().unwrap().len(), 45);
        assert_eq!(shown["nearly_full"], false);
    }

    #[tokio::test]
    async fn a_message_is_shown_with_the_day_on_which_it_goes() {
        // The clocks of these two are 26 hours apart, so they never show the same day.
        let mut days = Vec::new();
        for hours in [14, -12] {
            let zone = TimeZone::fixed(jiff::tz::offset(hours));
            let site = Site::with(VoicemailRules {
                zone: zone.clone(),
                ..rules()
            })
            .await;
            site.pair("101").await;
            site.leave(1).await;
            let left_at = site.office.messages("101").await[0].left_at;
            let goes = Timestamp::try_from(left_at + rules().keep_for).unwrap();
            let day = goes.to_zoned(zone).date().to_string();

            let shown = site
                .get(&format!("{EXTENSION}/voicemail"), "admin")
                .await
                .json();
            assert_eq!(shown["messages"][0]["delete_on"], day);
            let own = site.get("/api/v1/device/voicemail", "101").await.json();
            assert_eq!(own["messages"][0]["delete_on"], day);
            days.push(day);
        }
        assert_ne!(days[0], days[1]);
    }

    #[tokio::test]
    async fn administrators_play_messages_only_where_that_is_allowed() {
        for admins_play in [false, true] {
            let site = Site::with(VoicemailRules {
                admins_play,
                ..rules()
            })
            .await;
            let id = site.leave(1).await;
            let shown = site
                .get(&format!("{EXTENSION}/voicemail"), "admin")
                .await
                .json();
            assert_eq!(shown["can_play"], admins_play);
            let audio = format!("/api/v1/voicemail/{id}/audio");
            let heard = format!("/api/v1/voicemail/{id}/heard");
            let played = site.get(&audio, "admin").await;
            // It is still new to the person it is for.
            assert!(!site.office.messages("101").await[0].heard);
            let marked = site.call(Method::PUT, &heard, "admin", "").await;
            if admins_play {
                assert_eq!((played.status, marked.status), (200, 204));
                assert_eq!(played.body, recording(2));
                assert_eq!(site.plays_recorded().await, 1);
            } else {
                let not_allowed = (403, "not_allowed".to_owned());
                assert_eq!(played.refusal(), not_allowed);
                assert_eq!(marked.refusal(), not_allowed);
                // Whether there is such a message is not said either.
                let other = format!("/api/v1/voicemail/{}/audio", message_id(9));
                assert_eq!(site.get(&other, "admin").await.refusal(), not_allowed);
                assert_eq!(site.plays_recorded().await, 0);
            }
            // They can always delete one, even if it is only to make room.
            let message = format!("/api/v1/voicemail/{id}");
            let missing = (404, "message_not_found".to_owned());
            assert_eq!(
                site.call(Method::DELETE, &message, "admin", "")
                    .await
                    .status,
                204
            );
            let again = site.call(Method::DELETE, &message, "admin", "").await;
            assert_eq!(again.refusal(), missing);
            let odd = site.call(Method::DELETE, "/api/v1/voicemail/..%2f..", "admin", "");
            assert_eq!(odd.await.refusal(), missing);
        }
    }

    #[tokio::test]
    async fn a_phone_has_only_the_messages_of_its_extension() {
        let site = Site::new().await;
        site.office.add("102").await;
        for extension in ["101", "102"] {
            site.pair(extension).await;
        }
        let id = site.leave(1).await;
        let list = "/api/v1/device/voicemail";
        let mine = site.get(list, "101").await.json();
        assert_eq!(mine["messages"][0]["id"], json!(id));
        assert_eq!(site.get(list, "102").await.json(), json!({"messages": []}));

        let message = format!("{list}/{id}");
        let audio = format!("{message}/audio");
        for (method, path) in [
            (Method::GET, audio.clone()),
            (Method::PUT, format!("{message}/heard")),
            (Method::DELETE, message.clone()),
        ] {
            let answer = site.call(method, &path, "102", "").await;
            assert_eq!(
                answer.refusal(),
                (404, "message_not_found".into()),
                "{path}"
            );
        }
        assert_eq!(site.plays_recorded().await, 0);

        // A player asks for one part after the other.
        for (range, from, to) in [("bytes=0-99", 0, 100), ("bytes=100-", 100, 32_044)] {
            let request = Request::builder().uri(&audio).header(RANGE, range);
            let request = request.header(AUTHORIZATION, "Bearer 101");
            let part = site.ask(request, "").await;
            assert_eq!(part.status, 206);
            assert!(part.body == recording(2)[from..to], "{range}");
        }
        assert_eq!(site.plays_recorded().await, 1);

        let deleted = site.call(Method::DELETE, &message, "101", "").await;
        assert_eq!(deleted.status, 204);
        assert_eq!(site.get(list, "101").await.json(), json!({"messages": []}));
        assert_eq!(site.get(&audio, "101").await.status, 404);
        let sheet = site
            .office
            .folder(site.extension)
            .join(format!("{id}.json"));
        until(|| async { (!sheet.exists()).then_some(()) }).await;
    }

    /// Such as on a full disk. People hear their own messages, and nobody hears those of others
    /// without a trace.
    #[tokio::test]
    async fn a_play_that_cannot_be_recorded() {
        let site = Site::with(VoicemailRules {
            admins_play: true,
            ..rules()
        })
        .await;
        site.pair("101").await;
        let secret = site.hand_over().await;
        let id = site.leave(1).await;
        site.sql("ALTER TABLE audit RENAME TO away").await;
        let own = format!("/api/v1/device/voicemail/{id}/audio");
        assert_eq!(site.get(&own, "101").await.body, recording(2));
        let any = format!("/api/v1/voicemail/{id}/audio");
        let elsewhere = format!("{EXTENSION}/voicemail/messages/{id}/audio");
        for (path, token) in [(&any, "admin"), (&elsewhere, &*secret)] {
            let answer = site.get(path, token).await;
            assert_eq!(answer.refusal(), (500, "internal".into()), "{path}");
        }
        // What was not recorded is recorded the next time.
        site.sql("ALTER TABLE away RENAME TO audit").await;
        assert_eq!(site.get(&own, "101").await.status, 200);
        assert_eq!(site.plays_recorded().await, 1);
        assert_eq!(site.get(&elsewhere, &secret).await.body, recording(2));
        assert_eq!(site.plays_recorded().await, 2);
    }

    #[tokio::test]
    async fn a_recording_that_cannot_be_read_is_not_a_missing_one() {
        let site = Site::new().await;
        site.pair("101").await;
        let id = site.leave(1).await;
        let audio = format!("/api/v1/device/voicemail/{id}/audio");
        let volume = site.office.dir.path().join("voicemail");
        let away = site.office.dir.path().join("away");
        std::fs::rename(&volume, &away).unwrap();
        let answer = site.get(&audio, "101").await;
        assert_eq!(answer.refusal(), (503, "recording_unavailable".into()));
        std::fs::rename(&away, &volume).unwrap();
        assert_eq!(site.get(&audio, "101").await.status, 200);
    }

    #[tokio::test]
    async fn a_recording_that_is_gone_is_a_message_that_is_gone() {
        let site = Site::new().await;
        site.pair("101").await;
        let id = site.leave(1).await;
        let audio = format!("/api/v1/device/voicemail/{id}/audio");
        // The files are gone, and the list has not yet followed them.
        delete(&site.office.folder(site.extension), message_id(1));
        let answer = site.get(&audio, "101").await;
        assert_eq!(answer.refusal(), (404, "message_not_found".into()));
        // Which makes the list follow.
        until(|| async {
            let messages = site.office.messages("101").await;
            messages.is_empty().then_some(())
        })
        .await;
    }

    #[tokio::test]
    async fn a_new_person_finds_nothing_of_the_one_before() {
        let site = Site::new().await;
        let settings = VoicemailChange::default();
        site.office
            .mail_to("101", "sam@office.example", settings)
            .await;
        site.pair("101").await;
        site.leave(1).await;
        let key = site.mailed_key(1, "key").await;
        let path = format!("{EXTENSION}/new-person");
        for (body, status) in [
            (r#"{"name":""}"#, 400),
            ("{}", 400),
            (r#"{"name":"Alex"}"#, 200),
        ] {
            let answer = site.call(Method::POST, &path, "admin", body).await;
            assert_eq!(answer.status, status, "{body}");
        }
        let shown = site
            .get(&format!("{EXTENSION}/voicemail"), "admin")
            .await
            .json();
        assert_eq!(
            (&shown["mail_to"], &shown["messages"]),
            (&Value::Null, &json!([]))
        );
        assert_eq!(
            site.get(LINK, &key).await.refusal(),
            (403, "invalid_link".into())
        );
        assert_eq!(
            site.get("/api/v1/device/voicemail", "101").await.status,
            401
        );
        let list = site.get("/api/v1/extensions", "admin").await.json();
        assert_eq!(list[0]["name"], "Alex");
        assert_eq!(list[0]["devices"].as_array().unwrap().len(), 1);
        assert!(
            site.office
                .record()
                .await
                .contains(&"new_person".to_owned())
        );
        // Whoever had the mail until now is told.
        until(|| async { (site.server.received().len() == 2).then_some(()) }).await;
    }
}
