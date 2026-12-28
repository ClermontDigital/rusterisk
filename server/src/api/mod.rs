//! The HTTP API. The routes and their rules are listed in `docs/ARCHITECTURE.md`.

mod access;
mod accounts;
mod admin;
mod audio;
mod audit;
mod browsers;
mod connections;
mod cookie;
mod credentials;
mod device;
pub mod door;
mod error;
mod groups;
mod hours;
pub mod limit;
mod lines;
mod numbers;
mod offices;
mod session;
mod setup;
mod voicemail;
pub mod web;

use std::{
    future::{Future, ready},
    net::{IpAddr, Ipv4Addr},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use ::types::OfficeId;
use axum::{
    Json, Router,
    extract::{FromRequest, Request, State, rejection::JsonRejection},
    http::{Method, StatusCode},
    middleware::{from_fn_with_state, map_response},
};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use tokio::sync::Semaphore;
use tower_http::{limit::RequestBodyLimitLayer, timeout::TimeoutLayer};
use tracing::{error, warn};

use self::{
    access::{Access, Routes},
    door::OwnHost,
    error::ApiError,
    limit::{AtOnce, Budget, LogLimit, RateLimit, Recent, RefusalLimit},
    web::WebFiles,
};
use crate::{
    calls::{self, Answer},
    db::{Caller, ConnectionId, Db, DeskPhone, NewDevice, Refusal, Who},
    engine::Engine,
    mail::{Caretaker, Mailer},
    push::Pusher,
    shut::Gate,
    signin::{Checks, SignIn, site::SiteUrl},
    types::{
        AccountName, DeviceId, DisplayName, ExtensionNumber, MessageId, Secret, SipDigest,
        new_device_id, new_password,
    },
    voicemail::Voicemail,
    wake::Calls,
};

/// Every body this service accepts is a small JSON object.
const MAX_BODY_BYTES: usize = 16 * 1024;

/// In the log, in a minute. One page of the web GUI needs about ten.
pub const LINES_FOR_STRANGERS: usize = 60;

/// A player asks for a recording in several parts. All of them are one time of listening.
pub const ONE_PLAY: Duration = Duration::from_secs(10 * 60);

/// The servers of other systems: how many of their requests have room at the same time, how many
/// of them each can send at once and in a minute, and how many tickets each gets in a minute.
pub const OTHERS_AT_ONCE: usize = 16;
pub const AT_ONCE_PER_CONNECTION: usize = 5;
pub const REQUESTS_PER_CONNECTION: usize = 600;
pub const TICKETS_PER_CONNECTION: usize = 100;
/// What each of them can ask about messages at once and in a minute, which costs no ticket, how many
/// recordings each is sent at once, and how often each brings a new person in a day.
pub const MESSAGES_AT_ONCE_PER_CONNECTION: usize = 5;
pub const MESSAGES_PER_CONNECTION: usize = 300;
pub const RECORDINGS_PER_CONNECTION: usize = 10;
pub const NEW_PERSONS_PER_CONNECTION: usize = 20;
pub const NEW_PERSONS_WITHIN: Duration = Duration::from_secs(24 * 60 * 60);
/// More than an office does in a day, and far fewer than the record keeps. From here on whoever
/// looks after the site hears that a connection changes this much, or plays and changes so many
/// messages.
pub const MUCH_PER_CONNECTION: usize = 2_000;
pub const MUCH_WITHIN: Duration = Duration::from_secs(24 * 60 * 60);
pub const MUCH_SAID_EVERY: Duration = Duration::from_secs(60 * 60);
/// The same for a week, so that it is also heard of one that stays just below that number day
/// after day, before the record has lost what it did first.
pub const MUCH_IN_A_WEEK_PER_CONNECTION: usize = 5_000;
pub const A_WEEK: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// For so long, a connection whose secret came from outside its networks needs no room in the
/// record to be warned of: the database says once a day who has been told.
pub const ELSEWHERE_SAID_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// That a connection was used is written down this often.
pub const CONNECTION_USED: Duration = Duration::from_secs(60);

pub struct Service {
    pub gate: Gate,
    /// Where everything is that has to be kept.
    pub data_dir: PathBuf,
    pub db: Db,
    pub engine: Engine,
    pub calls: Arc<Calls>,
    pub pusher: Arc<Pusher>,
    pub voicemail: Arc<Voicemail>,
    pub mailer: Arc<Mailer>,
    /// Who gets a mail when somebody else may know a password.
    pub caretaker: Option<Caretaker>,
    pub sign_in: SignIn,
    pub web: WebFiles,
    pub ws_url: Option<String>,
    /// Where the internet reaches the call engine, for the provider of a line.
    pub external_address: Option<Ipv4Addr>,
    pub host: OwnHost,
    /// Those that are not valid. The log says what is wrong with them.
    pub ignored_settings: Vec<&'static str>,
    pub pairing_code_life: Duration,
    pub pair_limit: RateLimit,
    pub link_limit: RateLimit,
    pub refusal_limit: RefusalLimit,
    pub strangers_logged: LogLimit,
    /// Room for requests at the same time. Phones, pairing and links have their own, so that none
    /// of them can keep the admin out.
    pub requests: Semaphore,
    pub phones: Semaphore,
    pub pairings: Semaphore,
    pub links: Semaphore,
    /// Requests of each client, from the first look at who is asking until there is an answer.
    pub at_once: AtOnce<IpAddr>,
    /// Those of them that are still arriving. They have no room yet.
    pub arriving: AtOnce<IpAddr>,
    /// Changes that somebody tries out, by the ID of the session. Each has the database to itself.
    pub trials: AtOnce<String>,
    pub push_changes: Budget<DeviceId>,
    /// Who plays which message, once it is in the audit record.
    pub playing: Recent<(String, IpAddr, MessageId)>,
    /// Room for the requests of other systems, so that none of them keeps the admin out.
    pub others: Semaphore,
    /// The requests of each connection of another system, by its ID: at the same time, and in a
    /// minute.
    pub connections_at_once: AtOnce<u32>,
    pub connection_requests: Budget<u32>,
    /// The tickets that each of them gets in a minute.
    pub tickets: Budget<u32>,
    /// Which of them was used in the last minute, so that this is written down once.
    pub connections_used: Recent<u32>,
    /// What each of them asks about messages, apart from the rest, so that this never costs a
    /// ticket.
    pub messages_at_once: AtOnce<u32>,
    pub message_requests: Budget<u32>,
    /// The recordings that each of them is being sent.
    pub recordings: AtOnce<u32>,
    /// The new persons that each of them brings in a day.
    pub new_persons: Budget<u32>,
    /// What each of them has changed in a day, and apart from that the messages that it has
    /// played or changed, and for which of the two somebody was told within the hour.
    pub much: Budget<(u32, bool)>,
    /// The same in a week.
    pub much_in_a_week: Budget<(u32, bool)>,
    pub much_said: Recent<(u32, bool)>,
    /// The connections whose secret has come from outside their networks within the day.
    pub elsewhere_said: Recent<u32>,
}

type AppState = Arc<Service>;

pub fn router(service: Arc<Service>, longest_request: Duration) -> Router {
    let site = service.sign_in.site.as_ref();
    let only_https = site.is_some_and(SiteUrl::is_encrypted);
    routes()
        .build(service.clone())
        .layer(RequestBodyLimitLayer::new(MAX_BODY_BYTES))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::SERVICE_UNAVAILABLE,
            longest_request,
        ))
        .layer(map_response(error::shape_errors))
        .layer(from_fn_with_state(service.clone(), door::stay_shut))
        .layer(from_fn_with_state(service, door::pass))
        .layer(map_response(move |response| {
            ready(error::protect(response, only_https))
        }))
}

fn routes() -> Routes {
    use Access::{
        Admin, AdminIfAllowed, AdminOrPeople, Anyone, Confirmed, ConfirmedIfOutside,
        ConfirmedIfOutsideOrPeople, Device, MailLink, Messages, Own, PairingCode, People,
        SetupCode,
    };
    Routes::default()
        .add(Anyone, Method::GET, "/healthz", healthz)
        .add(Own, Method::GET, "/calls", calls)
        .add(Admin, Method::GET, "/api/v1/status", admin::status)
        .add(
            Admin,
            Method::POST,
            "/api/v1/engine/try-again",
            admin::try_site_again,
        )
        .add(
            AdminOrPeople,
            Method::GET,
            "/api/v1/extensions",
            admin::list,
        )
        .add(
            ConfirmedIfOutsideOrPeople,
            Method::POST,
            "/api/v1/extensions",
            admin::create,
        )
        .add(
            Admin,
            Method::DELETE,
            "/api/v1/extensions/{number}",
            admin::delete,
        )
        .add(
            Admin,
            Method::PATCH,
            "/api/v1/extensions/{number}",
            admin::rename,
        )
        .add(
            ConfirmedIfOutside,
            Method::POST,
            "/api/v1/extensions/{number}/devices",
            admin::add_desk_phone,
        )
        .add(
            ConfirmedIfOutside,
            Method::POST,
            "/api/v1/extensions/{number}/pairing",
            admin::start_pairing,
        )
        .add(
            Admin,
            Method::DELETE,
            "/api/v1/extensions/{number}/pairing",
            admin::cancel_pairing,
        )
        .add(
            Admin,
            Method::DELETE,
            "/api/v1/devices/{username}",
            admin::revoke_device,
        )
        .add(
            ConfirmedIfOutsideOrPeople,
            Method::POST,
            "/api/v1/extensions/{number}/new-person",
            voicemail::new_person,
        )
        .add(
            Messages,
            Method::GET,
            "/api/v1/extensions/{number}/voicemail/messages",
            voicemail::list_elsewhere,
        )
        .add(
            Messages,
            Method::GET,
            "/api/v1/extensions/{number}/voicemail/messages/{id}/audio",
            voicemail::play_elsewhere,
        )
        .add(
            Messages,
            Method::PUT,
            "/api/v1/extensions/{number}/voicemail/messages/{id}/heard",
            voicemail::mark_elsewhere,
        )
        .add(
            Messages,
            Method::DELETE,
            "/api/v1/extensions/{number}/voicemail/messages/{id}",
            voicemail::delete_elsewhere,
        )
        .add(
            Admin,
            Method::GET,
            "/api/v1/extensions/{number}/voicemail",
            voicemail::show,
        )
        .add(
            Admin,
            Method::PATCH,
            "/api/v1/extensions/{number}/voicemail",
            voicemail::change,
        )
        .add(
            Admin,
            Method::POST,
            "/api/v1/extensions/{number}/voicemail/test-mail",
            voicemail::test_mail,
        )
        .add(
            AdminIfAllowed,
            Method::GET,
            "/api/v1/voicemail/{id}/audio",
            voicemail::play_any,
        )
        .add(
            AdminIfAllowed,
            Method::PUT,
            "/api/v1/voicemail/{id}/heard",
            voicemail::mark_any,
        )
        .add(
            Admin,
            Method::DELETE,
            "/api/v1/voicemail/{id}",
            voicemail::delete_any,
        )
        .add(
            Device,
            Method::GET,
            "/api/v1/device/voicemail",
            voicemail::list_own,
        )
        .add(
            Device,
            Method::GET,
            "/api/v1/device/voicemail/{id}/audio",
            voicemail::play_own,
        )
        .add(
            Device,
            Method::PUT,
            "/api/v1/device/voicemail/{id}/heard",
            voicemail::mark_own,
        )
        .add(
            Device,
            Method::DELETE,
            "/api/v1/device/voicemail/{id}",
            voicemail::delete_own,
        )
        .add(
            MailLink,
            Method::GET,
            "/api/v1/voicemail-link",
            voicemail::show_linked,
        )
        .add(
            MailLink,
            Method::GET,
            "/api/v1/voicemail-link/audio",
            voicemail::play_linked,
        )
        .add(
            MailLink,
            Method::PUT,
            "/api/v1/voicemail-link/heard",
            voicemail::mark_linked,
        )
        .add(
            MailLink,
            Method::POST,
            "/api/v1/voicemail-link/renew",
            voicemail::renew_link,
        )
        .add(
            MailLink,
            Method::POST,
            "/api/v1/voicemail-link/confirm",
            voicemail::confirm,
        )
        .add(PairingCode, Method::POST, "/api/v1/pair", device::pair)
        .add(
            Device,
            Method::PUT,
            "/api/v1/device/push",
            device::set_push_target,
        )
        .add(
            Device,
            Method::GET,
            "/api/v1/device/calls/{call_id}",
            device::call_state,
        )
        .add(Device, Method::DELETE, "/api/v1/device", device::sign_out)
        .add(
            Admin,
            Method::PUT,
            "/api/v1/extensions/{number}/unanswered",
            groups::change_unanswered,
        )
        .add(
            Confirmed,
            Method::PUT,
            "/api/v1/extensions/{number}/outside",
            numbers::change_outside,
        )
        .add(
            ConfirmedIfOutsideOrPeople,
            Method::PUT,
            "/api/v1/extensions/{number}/browser",
            browsers::allow,
        )
        .add(
            AdminOrPeople,
            Method::DELETE,
            "/api/v1/extensions/{number}/browser",
            browsers::end,
        )
        .add(
            People,
            Method::POST,
            "/api/v1/extensions/{number}/browser/tickets",
            connections::ticket,
        )
        .add(
            ConfirmedIfOutside,
            Method::PUT,
            "/api/v1/extensions/{number}/connection",
            connections::hand_over,
        )
        .add(Admin, Method::GET, "/api/v1/connections", connections::list)
        .add(
            Confirmed,
            Method::POST,
            "/api/v1/connections",
            connections::create,
        )
        .add(
            Confirmed,
            Method::POST,
            "/api/v1/connections/{id}/secret",
            connections::new_secret,
        )
        .add(
            Admin,
            Method::DELETE,
            "/api/v1/connections/{id}",
            connections::remove,
        )
        .add(Admin, Method::GET, "/api/v1/origins", browsers::origins)
        .add(
            Confirmed,
            Method::POST,
            "/api/v1/origins",
            browsers::add_origin,
        )
        .add(
            Confirmed,
            Method::DELETE,
            "/api/v1/origins",
            browsers::remove_origin,
        )
        .add(Admin, Method::GET, "/api/v1/groups", groups::list)
        .add(Admin, Method::POST, "/api/v1/groups", groups::create)
        .add(Admin, Method::PATCH, "/api/v1/groups/{id}", groups::change)
        .add(Admin, Method::DELETE, "/api/v1/groups/{id}", groups::delete)
        .add(Admin, Method::GET, "/api/v1/offices", offices::list)
        .add(Confirmed, Method::POST, "/api/v1/offices", offices::create)
        .add(
            Confirmed,
            Method::PATCH,
            "/api/v1/offices/{id}",
            offices::change,
        )
        .add(
            Confirmed,
            Method::DELETE,
            "/api/v1/offices/{id}",
            offices::delete,
        )
        .add(
            Confirmed,
            Method::PUT,
            "/api/v1/desk-phones/office",
            offices::place_desk_phones,
        )
        .add(
            Admin,
            Method::PUT,
            "/api/v1/offices/{id}/name",
            offices::rename,
        )
        .add(Admin, Method::GET, "/api/v1/hours", hours::list)
        .add(Admin, Method::POST, "/api/v1/hours", hours::create)
        .add(Admin, Method::PUT, "/api/v1/hours/{id}", hours::change)
        .add(Admin, Method::DELETE, "/api/v1/hours/{id}", hours::delete)
        .add(Admin, Method::GET, "/api/v1/lines", lines::list)
        .add(Confirmed, Method::POST, "/api/v1/lines", lines::create)
        .add(Confirmed, Method::PUT, "/api/v1/lines/order", lines::order)
        .add(
            Confirmed,
            Method::PATCH,
            "/api/v1/lines/{id}",
            lines::change,
        )
        .add(
            Confirmed,
            Method::DELETE,
            "/api/v1/lines/{id}",
            lines::delete,
        )
        .add(Admin, Method::PUT, "/api/v1/lines/{id}/name", lines::rename)
        .add(
            Confirmed,
            Method::PUT,
            "/api/v1/lines/{id}/emergency",
            lines::set_route,
        )
        .add(
            Confirmed,
            Method::DELETE,
            "/api/v1/lines/{id}/emergency",
            lines::remove_route,
        )
        .add(
            Confirmed,
            Method::PUT,
            "/api/v1/lines/{id}/proof",
            lines::prove,
        )
        .add(
            Admin,
            Method::DELETE,
            "/api/v1/lines/{id}/proof",
            lines::take_back_proof,
        )
        .add(Admin, Method::GET, "/api/v1/numbers", numbers::list)
        .add(Confirmed, Method::POST, "/api/v1/numbers", numbers::create)
        .add(Confirmed, Method::PATCH, "/api/v1/numbers", numbers::change)
        .add(
            Confirmed,
            Method::DELETE,
            "/api/v1/numbers",
            numbers::delete,
        )
        .add(
            Admin,
            Method::PUT,
            "/api/v1/numbers/{number}/name",
            numbers::rename,
        )
        .add(Admin, Method::GET, "/api/v1/limits", lines::limits)
        .add(
            Confirmed,
            Method::PUT,
            "/api/v1/limits",
            lines::change_limits,
        )
        .add(Admin, Method::GET, "/api/v1/audit", audit::list)
        .add(Anyone, Method::GET, "/api/v1/session", session::show)
        .add(
            Access::SignIn,
            Method::POST,
            "/api/v1/session",
            session::sign_in,
        )
        .add(Admin, Method::DELETE, "/api/v1/session", session::sign_out)
        .add(SetupCode, Method::POST, "/api/v1/setup/start", setup::start)
        .add(
            SetupCode,
            Method::POST,
            "/api/v1/setup/finish",
            setup::finish,
        )
        .add(Admin, Method::GET, "/api/v1/accounts", accounts::list)
        .add(Confirmed, Method::POST, "/api/v1/accounts", accounts::offer)
        .add(
            Confirmed,
            Method::DELETE,
            "/api/v1/accounts/{name}",
            accounts::delete,
        )
        .add(
            Confirmed,
            Method::PUT,
            "/api/v1/account/password",
            accounts::change_password,
        )
        .add(
            Confirmed,
            Method::POST,
            "/api/v1/account/authenticator/start",
            setup::start_replacing,
        )
        .add(
            Admin,
            Method::POST,
            "/api/v1/account/authenticator/finish",
            setup::finish_replacing,
        )
        .add(Anyone, Method::GET, "/", web::page)
        .add(Anyone, Method::GET, "/setup", web::page)
        .add(Anyone, Method::GET, "/extensions/{number}", web::page)
        .add(Anyone, Method::GET, "/groups", web::page)
        .add(Anyone, Method::GET, "/numbers", web::page)
        .add(Anyone, Method::GET, "/hours", web::page)
        .add(Anyone, Method::GET, "/offices", web::page)
        .add(Anyone, Method::GET, "/lines", web::page)
        .add(Anyone, Method::GET, "/lines/{line}", web::page)
        .add(Anyone, Method::GET, "/emergency", web::page)
        .add(Anyone, Method::GET, "/systems", web::page)
        .add(Anyone, Method::GET, "/activity", web::page)
        .add(Anyone, Method::GET, "/account", web::page)
        .add(Anyone, Method::GET, "/pair", web::page)
        .add(Anyone, Method::GET, "/voicemail", web::page)
        .add(Anyone, Method::GET, "/icon.svg", web::icon)
        .add(Anyone, Method::GET, "/assets/{file}", web::asset)
}

/// The answer to a change. Whoever removes a phone has to know if it may still ring.
#[derive(Serialize)]
struct Outcome {
    applied: bool,
}

impl Service {
    async fn tell_engine(&self) -> Json<Outcome> {
        let applied = self.engine.apply().await;
        Json(Outcome { applied })
    }

    /// For something new in an extension, which an engine may not like.
    async fn tell_engine_of(&self, number: &ExtensionNumber) -> Json<Outcome> {
        let applied = self.engine.apply_to(number, None).await;
        Json(Outcome { applied })
    }

    /// For a change after which calls that nobody takes at an extension come to its messages.
    /// Where those would be one step too many, the engine is not told of them, and this change
    /// is not in use.
    async fn tell_engine_of_messages(&self, number: &ExtensionNumber) -> Json<Outcome> {
        // Where an engine has refused the `then`, the messages do not take its place.
        let rows = [
            format!("extension {number}"),
            format!("then of extension {number}"),
            format!("{}{number}", crate::site::MESSAGES_OF),
        ];
        let applied = self.engine.apply_with(&rows).await;
        Json(Outcome { applied })
    }

    fn checks(&self) -> Result<&Checks, ApiError> {
        self.sign_in.checks.as_ref().ok_or(ApiError::SIGN_IN_OFF)
    }

    fn record_refusal(self: &Arc<Self>, refusal: Refusal, address: IpAddr) {
        self.record_refusal_for(refusal, address, None);
    }

    /// Does not hold up the answer, and is done even if nobody waits for that.
    fn record_refusal_for(
        self: &Arc<Self>,
        refusal: Refusal,
        address: IpAddr,
        account: Option<AccountName>,
    ) {
        let now = Instant::now();
        if !self.refusal_limit.is_worth_recording(refusal, address, now) {
            return;
        }
        let service = self.clone();
        tokio::spawn(async move {
            let recorded = service
                .db
                .record_refusal(refusal, address, account.as_ref());
            if let Err(error) = recorded.await {
                error!(%error, ?refusal, "a refusal is missing from the audit record");
            }
            if let (Refusal::SecondFactor, Some(account)) = (refusal, account) {
                service.warn_of_guesses(&account).await;
            }
        });
    }

    /// One more change of a connection, or one more message that it has played or changed.
    /// The record keeps only the newest of each, so past a number that no office reaches,
    /// whoever looks after the site hears of it while the record still has the beginning.
    fn counts_for_the_day(self: &Arc<Self>, caller: &Caller, about_messages: bool) {
        self.counts_at(caller, about_messages, Instant::now());
    }

    /// The same at a time that a test names.
    fn counts_at(self: &Arc<Self>, caller: &Caller, about_messages: bool, now: Instant) {
        let Who::Connection(asking) = &caller.who else {
            return;
        };
        let key = (asking.id.0, about_messages);
        // Both count each one, whatever the other says.
        let much_today = self.much.take(&key, now).is_err();
        let much_this_week = self.much_in_a_week.take(&key, now).is_err();
        if !(much_today || much_this_week) || self.much_said.has(&key, now) {
            return;
        }
        let in_a_week = !much_today;
        self.much_said.remember(key, now);
        let (service, connection, name) = (self.clone(), asking.id, asking.name.clone());
        tokio::spawn(async move {
            let caretaker = service.caretaker.as_ref();
            let letter = |to: &Caretaker| to.does_much(&name, about_messages, in_a_week);
            let mail = caretaker.map(|to| (&to.address, letter(to)));
            let word = if about_messages {
                "many_messages"
            } else {
                "many_changes"
            };
            match service.db.warn_of_connection(word, connection, mail).await {
                Ok(true) => {
                    warn!(
                        connection = %name, about_messages, in_a_week,
                        "another system does more than an office does"
                    );
                    service.mailer.look_soon();
                }
                Ok(false) => {}
                Err(error) => error!(%error, "a warning about another system is missing"),
            }
        });
    }

    /// The right secret of a connection has come from outside its networks. Like every refusal,
    /// this holds up no answer.
    fn secret_from_elsewhere(
        self: &Arc<Self>,
        connection: ConnectionId,
        name: DisplayName,
        address: IpAddr,
    ) {
        let refusal = Refusal::ConnectionElsewhere;
        let now = Instant::now();
        let is_recorded = self.refusal_limit.is_worth_recording(refusal, address, now);
        // The room in the record is one for all connections. The first time in a day that it is
        // this one, somebody is told all the same.
        if !is_recorded && self.elsewhere_said.has(&connection.0, now) {
            return;
        }
        self.elsewhere_said.remember(connection.0, now);
        let service = self.clone();
        tokio::spawn(async move {
            if is_recorded {
                let recorded = service.db.record_secret_elsewhere(&name, address);
                if let Err(error) = recorded.await {
                    error!(%error, ?refusal, "a refusal is missing from the audit record");
                }
            }
            let caretaker = service.caretaker.as_ref();
            let mail = caretaker.map(|to| (&to.address, to.secret_elsewhere(&name, address)));
            match service
                .db
                .warn_of_connection("secret_elsewhere", connection, mail)
                .await
            {
                Ok(true) => {
                    warn!(
                        connection = %name, %address,
                        "the secret of another system was used from outside its networks"
                    );
                    service.mailer.look_soon();
                }
                Ok(false) => {}
                Err(error) => error!(%error, "a warning about a secret is missing"),
            }
        });
    }

    async fn warn_of_guesses(&self, account: &AccountName) {
        let caretaker = self.caretaker.as_ref();
        let mail = caretaker.map(|to| (&to.address, to.password_known(account)));
        match self.db.warn_of_guesses(account, mail).await {
            Ok(true) => {
                warn!(%account, "somebody else may know the password of an account");
                self.mailer.look_soon();
            }
            Ok(false) => {}
            Err(error) => error!(%error, "a warning about a password is missing"),
        }
    }
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
}

/// Says that this service is up. Neither an engine that is down nor pages that are shut are a
/// reason to start it again.
async fn healthz(State(state): State<AppState>) -> Json<Health> {
    let status = state.gate.health().await;
    Json(Health { status })
}

/// For `rusterisk-server calls`, which waits. This never does.
async fn calls(State(state): State<AppState>) -> Json<Answer> {
    Json(calls::look(&state.engine, &state.db).await)
}

/// What a new phone needs to sign in. The password exists only here and in the answer.
struct NewCredentials {
    username: DeviceId,
    password: Secret,
    digest: SipDigest,
}

impl NewCredentials {
    fn generate() -> Self {
        let username = new_device_id();
        let password = new_password();
        let digest = SipDigest::new(&username, &password);
        Self {
            username,
            password,
            digest,
        }
    }
}

impl NewCredentials {
    /// The office is where it stands, if somebody has said it.
    fn phone(&self, office: Option<u32>) -> DeskPhone {
        DeskPhone {
            username: self.username.clone(),
            digest: self.digest.clone(),
            office: office.map(OfficeId),
        }
    }
}

impl<'a> From<&'a NewCredentials> for NewDevice<'a> {
    fn from(new: &'a NewCredentials) -> Self {
        Self {
            username: &new.username,
            digest: &new.digest,
        }
    }
}

/// A JSON body, with refusals that do not repeat what the parser or the caller said.
struct Body<T>(T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for Body<T> {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, ApiError> {
        match Json::from_request(request, state).await {
            Ok(Json(body)) => Ok(Self(body)),
            Err(JsonRejection::JsonSyntaxError(_)) => Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "invalid_json",
                "The body is not valid JSON.",
            )),
            Err(JsonRejection::JsonDataError(_)) => Err(ApiError::INVALID_FIELDS),
            Err(other) => Err(ApiError::from_status(other.status())),
        }
    }
}

/// For a field that can be `null`, which is something else than one that is not there.
fn even_null<'de, D, T>(from: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(from).map(Some)
}

/// The number in an address such as `/api/v1/lines/5`, written in the one way that there is: with
/// digits only, and with no zero in front. Whatever else stands there names nothing, so each
/// thing has one address.
fn existing_id(id: &str) -> Result<u32, ApiError> {
    let is_plain = id.bytes().all(|byte| byte.is_ascii_digit());
    let is_plain = is_plain && (id == "0" || !id.starts_with('0'));
    let id = id.parse().ok().filter(|_| is_plain);
    id.ok_or(ApiError::NOT_FOUND)
}

/// Runs a change to its end even if the caller hangs up. Otherwise the database could be changed
/// without anyone telling the engine.
async fn to_the_end<T: Send + 'static, E: From<ApiError> + Send + 'static>(
    change: impl Future<Output = Result<T, E>> + Send + 'static,
) -> Result<T, E> {
    tokio::spawn(change)
        .await
        .unwrap_or_else(|_| Err(ApiError::INTERNAL.into()))
}

#[cfg(test)]
mod tests {
    use std::{fs, net::Ipv4Addr, path::Path, time::SystemTime};

    use ::types::limits::SERVER_USER;
    use jiff::tz::TimeZone;
    use sqlx::{ConnectOptions, sqlite::SqliteConnectOptions};
    use tempfile::TempDir;
    use tokio::time::timeout;
    use tower::ServiceExt;
    use tracing::Level;

    use super::*;
    use crate::{
        api::door::Client,
        config::Config,
        db::{Asking, NewMobile, Patience},
        engine::{EngineSettings, EngineTiming},
        fake_engine::FakeEngine,
        mail::MailTiming,
        push::{Network, PushSettings, PushTiming, Reach},
        shut::Trial,
        site::Facts,
        test_log::capture,
        types::{
            ConnectionKey, DeviceName, DisplayName, MailAddress, PairingCode, Platform, SecretHash,
        },
        voicemail::{VoicemailRules, office::until},
    };

    /// Or `/lines/5`, `/lines/+5` and `/lines/05` would be the same line.
    #[test]
    fn a_number_in_an_address_is_written_in_one_way() {
        for (written, id) in [("0", 0), ("5", 5), ("4294967295", u32::MAX)] {
            assert_eq!(existing_id(written).ok(), Some(id), "{written}");
        }
        for odd in [
            "",
            "+5",
            "-5",
            "05",
            "00",
            " 5",
            "5 ",
            "5.0",
            "0x5",
            "4294967296",
            "x",
        ] {
            assert!(existing_id(odd).is_err(), "{odd:?}");
        }
    }

    /// Who sends the requests of these tests.
    pub const HERE: Client = Client {
        address: IpAddr::V4(Ipv4Addr::LOCALHOST),
        is_own: false,
    };

    /// Looks for the engine at `engine.sock` in this folder.
    pub fn engine(dir: &Path, db: &Db) -> Engine {
        let settings = EngineSettings {
            socket: dir.join("engine.sock"),
            user: SERVER_USER,
            facts: Facts {
                zone: "UTC".into(),
                reach: Reach {
                    apns: true,
                    fcm: true,
                },
                uses_lines: false,
                most_minutes_a_day: None,
            },
            start_empty: false,
            caretaker: None,
            gate: Gate::for_tests(dir, None),
            messages: Arc::new(Voicemail::new(VoicemailRules::default())),
        };
        let timing = EngineTiming {
            retry_first: Duration::from_millis(10),
            retry_longest: Duration::from_millis(50),
            ..EngineTiming::default()
        };
        Engine::start(db.clone(), settings, timing).0
    }

    /// A service with the admin token `admin` and one phone with the token `device`.
    pub async fn state() -> (TempDir, AppState) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("test.db")).await.unwrap();
        let number = ExtensionNumber::parse("101").unwrap();
        let desk = NewCredentials::generate();
        let phone = NewCredentials::generate();
        let code = SecretHash::of(PairingCode::generate().expose());
        let by = Caller::admin();
        db.create_extension(
            &by,
            &number,
            &DisplayName::parse("Reception").unwrap(),
            NewDevice::from(&desk),
        )
        .await
        .unwrap();
        let later = SystemTime::now() + Duration::from_secs(60);
        db.create_pairing_code(&by, &number, &code, later)
            .await
            .unwrap();
        db.pair(
            &by,
            &code,
            NewMobile {
                device: NewDevice::from(&phone),
                name: &DeviceName::parse("Phone").unwrap(),
                platform: Platform::Android,
                token_hash: &SecretHash::of("device"),
                connection_key: ConnectionKey::generate().hash(),
            },
        )
        .await
        .unwrap();

        let engine = engine(dir.path(), &db);
        let config = Config::default();
        let voicemail = Arc::new(Voicemail::new(config.voicemail.clone()));
        let mailer = Arc::new(Mailer::new(
            &config.mail,
            None,
            config.voicemail.zone,
            db.clone(),
            voicemail.clone(),
            Arc::default(),
            MailTiming::default(),
        ));
        let state = service(dir.path(), db, engine, voicemail, mailer).await;
        (dir, state)
    }

    /// A service made of these parts, with the admin token `admin`.
    pub async fn service(
        data_dir: &Path,
        db: Db,
        engine: Engine,
        voicemail: Arc<Voicemail>,
        mailer: Arc<Mailer>,
    ) -> AppState {
        let config = Config {
            data_dir: data_dir.into(),
            url: Some("http://localhost:8080".parse().unwrap()),
            ..Config::default()
        };
        let vault = crate::signin::vault(&config, Trial::Off);
        let db = db.with_vault(vault.as_ref().ok().cloned());
        let mut sign_in = SignIn::start(&config, &db, vault, Trial::Off).await;
        sign_in.admin_token = Some(SecretHash::of("admin"));
        fs::create_dir_all(data_dir.join("trial")).unwrap();
        Arc::new(Service {
            gate: Gate::for_tests(data_dir, None),
            data_dir: data_dir.into(),
            db,
            engine,
            calls: Arc::default(),
            pusher: Arc::new(Pusher::new(
                &PushSettings::default(),
                PushTiming::default(),
                Network::internet(),
            )),
            voicemail,
            mailer,
            caretaker: Some(Caretaker {
                address: MailAddress::parse("sam@office.example").unwrap(),
                url: None,
                zone: TimeZone::UTC,
            }),
            sign_in,
            web: WebFiles::default(),
            ws_url: Some("wss://pbx.example/ws".into()),
            external_address: None,
            host: OwnHost {
                name: "test".parse().ok(),
                any_port: false,
            },
            ignored_settings: Vec::new(),
            pairing_code_life: Duration::from_secs(600),
            pair_limit: RateLimit::new(10),
            link_limit: RateLimit::new(10),
            refusal_limit: RefusalLimit::new(60),
            strangers_logged: LogLimit::new(LINES_FOR_STRANGERS),
            requests: Semaphore::new(64),
            phones: Semaphore::new(64),
            pairings: Semaphore::new(16),
            links: Semaphore::new(16),
            at_once: AtOnce::new(64),
            arriving: AtOnce::new(32),
            trials: AtOnce::new(1),
            push_changes: Budget::new(10),
            playing: Recent::new(ONE_PLAY),
            others: Semaphore::new(OTHERS_AT_ONCE),
            connections_at_once: AtOnce::new(AT_ONCE_PER_CONNECTION),
            connection_requests: Budget::new(REQUESTS_PER_CONNECTION),
            tickets: Budget::new(TICKETS_PER_CONNECTION),
            connections_used: Recent::new(CONNECTION_USED),
            messages_at_once: AtOnce::new(MESSAGES_AT_ONCE_PER_CONNECTION),
            message_requests: Budget::new(MESSAGES_PER_CONNECTION),
            recordings: AtOnce::new(RECORDINGS_PER_CONNECTION),
            new_persons: Budget::every(NEW_PERSONS_PER_CONNECTION, NEW_PERSONS_WITHIN),
            much: Budget::every(MUCH_PER_CONNECTION, MUCH_WITHIN),
            much_in_a_week: Budget::every(MUCH_IN_A_WEEK_PER_CONNECTION, A_WEEK),
            much_said: Recent::new(MUCH_SAID_EVERY),
            elsewhere_said: Recent::new(ELSEWHERE_SAID_EVERY),
        })
    }

    /// Somebody has the right password of an account, and enters wrong codes from one address.
    async fn guess(dir: &Path, state: &Arc<Service>) {
        let options = SqliteConnectOptions::new().filename(dir.join("test.db"));
        let mut database = options.connect().await.unwrap();
        sqlx::query("INSERT INTO accounts (id, name, created_at) VALUES ('a', 'alice', 0)")
            .execute(&mut database)
            .await
            .unwrap();
        let alice = AccountName::parse("alice").unwrap();
        let address = IpAddr::from([192, 0, 2, 1]);
        for _ in 0..12 {
            state.record_refusal_for(Refusal::SecondFactor, address, Some(alice.clone()));
        }
    }

    #[tokio::test]
    async fn without_a_caretaker_the_log_says_that_somebody_guesses() {
        let (dir, mut state) = state().await;
        Arc::get_mut(&mut state).unwrap().caretaker = None;
        let (logged, _guard) = capture(Level::WARN);
        guess(dir.path(), &state).await;
        let says = "somebody else may know the password";
        until(|| async { logged.text().contains(says).then_some(()) }).await;
    }

    #[tokio::test]
    async fn the_caretaker_hears_that_somebody_guesses_with_the_right_password() {
        let (dir, state) = state().await;
        guess(dir.path(), &state).await;
        let mail = until(|| async {
            let patience = Patience {
                tries: 1,
                timeouts: 1,
                longest_wait: Duration::from_secs(60),
            };
            let due = state.db.due_notices(SystemTime::now(), patience).await;
            due.unwrap().pop()
        });
        let mail = mail.await;
        assert_eq!(mail.address.expose(), "sam@office.example");
        assert_eq!(mail.subject, "Somebody else may know a password");
        assert!(mail.text.contains("the account alice many times"));
    }

    /// From outside its networks, a right secret is how a stolen one shows. Every address that it
    /// comes from is in the record, and the mail comes once.
    #[tokio::test]
    async fn the_caretaker_hears_once_that_a_secret_came_from_somewhere_else() {
        let (dir, state) = state().await;
        let name = DisplayName::parse("Platform").unwrap();
        for address in [[198, 51, 100, 1], [203, 0, 113, 9], [198, 51, 100, 1]] {
            state.secret_from_elsewhere(ConnectionId(7), name.clone(), IpAddr::from(address));
        }
        let options = SqliteConnectOptions::new().filename(dir.path().join("test.db"));
        let recorded = "SELECT count(*) FROM audit WHERE kind = 'serious-refusal' \
                        AND action = 'connection_elsewhere' AND who_kind = 'connection' \
                        AND who_name = 'Platform'";
        let mails = "SELECT count(*) FROM mail_notices";
        let counts = || async {
            let mut database = options.clone().connect().await.unwrap();
            let mut count = async |sql| -> i64 {
                let count = sqlx::query_scalar(sql).fetch_one(&mut database);
                count.await.unwrap()
            };
            (count(recorded).await, count(mails).await)
        };
        // The third came from where the first came from, within the hour.
        let both = until(|| async { Some(counts().await).filter(|both| *both == (2, 1)) });
        both.await;
        // Nobody is told again within the day, whoever asks.
        let connection = ConnectionId(7);
        let again = state
            .db
            .warn_of_connection("secret_elsewhere", connection, None);
        assert!(!again.await.unwrap());
        assert_eq!(counts().await, (2, 1));
        let patience = Patience {
            tries: 1,
            timeouts: 1,
            longest_wait: Duration::from_secs(60),
        };
        let due = state.db.due_notices(SystemTime::now(), patience).await;
        let mail = due.unwrap().pop().unwrap();
        assert_eq!(mail.address.expose(), "sam@office.example");
        let subject = "The secret of another system came from somewhere else";
        assert_eq!(mail.subject, subject);
        assert!(mail.text.contains("the connection \"Platform\""));
        let from = mail.text.contains("198.51.100.1") || mail.text.contains("203.0.113.9");
        assert!(from, "{}", mail.text);
    }

    /// The record keeps the newest entries of other systems. Before one of them has pushed out
    /// what it did first, somebody hears of it: once for what it changes, and once for messages.
    #[tokio::test]
    async fn the_caretaker_hears_when_another_system_does_much_in_a_day() {
        let (_dir, state) = state().await;
        let caller = another_system();
        let subjects = || async {
            let notices = notices(&state).await.into_iter();
            notices.map(|(subject, _)| subject).collect::<Vec<_>>()
        };
        let about_messages = "Another system plays unusually many messages";
        let about_changes = "Another system changes unusually much";
        // An administrator can do as much as they like.
        for _ in 0..=MUCH_PER_CONNECTION {
            state.counts_for_the_day(&Caller::admin(), true);
            state.counts_for_the_day(&caller, true);
        }
        let one = until(|| async { Some(subjects().await).filter(|it| !it.is_empty()) });
        assert_eq!(one.await, [about_messages]);
        for _ in 0..MUCH_PER_CONNECTION {
            state.counts_for_the_day(&caller, true);
            state.counts_for_the_day(&caller, false);
        }
        tokio::task::yield_now().await;
        assert_eq!(subjects().await, [about_messages]);
        state.counts_for_the_day(&caller, false);
        let both = until(|| async { Some(subjects().await).filter(|it| it.len() > 1) });
        assert_eq!(both.await, [about_changes, about_messages]);
    }

    /// One that stays just below that number day after day is heard of as well, before the
    /// record has lost what it did first.
    #[tokio::test]
    async fn the_caretaker_hears_of_another_system_that_does_much_day_after_day() {
        let (_dir, state) = state().await;
        let caller = another_system();
        let start = Instant::now();
        let a_day = MUCH_WITHIN + Duration::from_secs(1);
        let below = MUCH_PER_CONNECTION - 1;
        let rest = MUCH_IN_A_WEEK_PER_CONNECTION - 2 * below;
        assert!(rest < below);
        for (day, times) in [(0, below), (1, below), (2, rest)] {
            for _ in 0..times {
                state.counts_at(&caller, true, start + a_day * day);
            }
        }
        tokio::task::yield_now().await;
        assert!(notices(&state).await.is_empty());
        state.counts_at(&caller, true, start + a_day * 2);
        let one = until(|| async { Some(notices(&state).await).filter(|it| !it.is_empty()) });
        let one = one.await;
        let [(subject, text)] = one.as_slice() else {
            panic!("{one:?}");
        };
        assert_eq!(subject, "Another system plays unusually many messages");
        assert!(text.contains("more than 5,000 voicemail messages within seven days"));
        // What it changes is counted apart.
        state.counts_at(&caller, false, start + a_day * 2);
        assert!(!state.much_said.has(&(7, false), start + a_day * 2));
        tokio::task::yield_now().await;
        assert_eq!(notices(&state).await.len(), 1);
        // What it did on the first day counts for seven days, and no longer.
        let key = (7, true);
        let almost = start + A_WEEK - Duration::from_secs(1);
        assert!(state.much_in_a_week.take(&key, almost).is_err());
        assert!(state.much_in_a_week.take(&key, start + A_WEEK).is_ok());
    }

    /// The room in the record for secrets from elsewhere is one for all connections. One of them
    /// that fills it takes the warning from no other.
    #[tokio::test]
    async fn a_secret_from_many_networks_hides_no_warning_about_another() {
        let (_dir, state) = state().await;
        let loud = DisplayName::parse("Platform").unwrap();
        for network in 0..=60 {
            let address = IpAddr::from([198, 51, network, 1]);
            state.secret_from_elsewhere(ConnectionId(7), loud.clone(), address);
        }
        let quiet = DisplayName::parse("Reception").unwrap();
        let address = IpAddr::from([203, 0, 113, 9]);
        assert!(!state.refusal_limit.is_worth_recording(
            Refusal::ConnectionElsewhere,
            address,
            Instant::now()
        ));
        state.secret_from_elsewhere(ConnectionId(8), quiet.clone(), address);
        // A second time it needs room like every other.
        state.secret_from_elsewhere(ConnectionId(8), quiet, IpAddr::from([203, 0, 113, 10]));
        let both = until(|| async { Some(notices(&state).await).filter(|it| it.len() == 2) });
        let both = both.await;
        let about = |name: &str| {
            let name = format!("the connection \"{name}\"");
            both.iter().filter(|(_, text)| text.contains(&name)).count()
        };
        assert_eq!((about("Platform"), about("Reception")), (1, 1), "{both:?}");
    }

    /// A connection of another system that asks.
    fn another_system() -> Caller {
        let asking = Asking {
            id: ConnectionId(7),
            name: DisplayName::parse("Platform").unwrap(),
            secret: SecretHash::of("its secret"),
            hears_messages: true,
        };
        Caller {
            who: Who::Connection(asking),
            address: IpAddr::from([192, 0, 2, 7]),
            session: None,
        }
    }

    /// The subject and the text of each mail that waits for whoever looks after the site, in
    /// the order of their subjects.
    async fn notices(state: &AppState) -> Vec<(String, String)> {
        let patience = Patience {
            tries: 1,
            timeouts: 1,
            longest_wait: Duration::from_secs(60),
        };
        let due = state.db.due_notices(SystemTime::now(), patience).await;
        let due = due.unwrap().into_iter();
        let mut notices: Vec<_> = due.map(|it| (it.subject, it.text)).collect();
        notices.sort();
        notices
    }

    /// When a connection closes, its request is dropped wherever it was. Here that is while the
    /// change waits for the database, which another program has locked.
    #[tokio::test]
    async fn a_change_goes_on_when_the_caller_hangs_up() {
        type Check = fn(&link::Site) -> bool;
        let new = r#"{"number":"102","name":"New"}"#;
        let renamed = r#"{"name":"New"}"#;
        let phone = r#"{"code":"spare","device_name":"New","platform":"ios"}"#;
        let push = r#"{"provider":"fcm","token":"x","environment":"production"}"#;
        let extension = "/api/v1/extensions/101";
        let devices = "/api/v1/extensions/101/devices";
        let all: [(Method, &str, &str, &str, Check); 7] = [
            (Method::POST, "/api/v1/extensions", "admin", new, |site| {
                site.extensions.len() == 2
            }),
            (Method::PATCH, extension, "admin", renamed, |site| {
                site.extensions[0].name.as_str() == "New"
            }),
            (Method::DELETE, extension, "admin", "", |site| {
                site.extensions.is_empty()
            }),
            (Method::POST, devices, "admin", "", |site| {
                site.extensions[0].devices.len() == 3
            }),
            (Method::POST, "/api/v1/pair", "", phone, |site| {
                site.extensions[0].devices.len() == 3
            }),
            (Method::PUT, "/api/v1/device/push", "device", push, |site| {
                site.extensions[0].devices.iter().any(|d| d.can_wake)
            }),
            (Method::DELETE, "/api/v1/device", "device", "", |site| {
                site.extensions[0].devices.len() == 1
            }),
        ];
        for (method, path, token, body, is_changed) in all {
            let (dir, state) = state().await;
            let number = ExtensionNumber::parse("101").unwrap();
            let later = SystemTime::now() + Duration::from_secs(60);
            state
                .db
                .create_pairing_code(&Caller::admin(), &number, &SecretHash::of("spare"), later)
                .await
                .unwrap();
            let fake = FakeEngine::start(dir.path());
            let before = fake.until(|site| site.extensions.len() == 1).await;
            assert!(!is_changed(&before), "{method} {path}");

            let options = SqliteConnectOptions::new().filename(dir.path().join("test.db"));
            let mut other = options.connect().await.unwrap();
            sqlx::query("BEGIN IMMEDIATE")
                .execute(&mut other)
                .await
                .unwrap();
            let request = Request::builder()
                .method(method.clone())
                .uri(path)
                .header("Authorization", format!("Bearer {token}"))
                .header("Content-Type", "application/json")
                .extension(HERE)
                .body(axum::body::Body::from(body))
                .unwrap();
            let answer = routes().build(state).oneshot(request);
            let answer = timeout(Duration::from_millis(300), answer).await;
            assert!(answer.is_err(), "{method} {path} was answered: {answer:?}");
            sqlx::query("ROLLBACK").execute(&mut other).await.unwrap();

            let done = timeout(Duration::from_secs(20), fake.until(is_changed)).await;
            assert!(done.is_ok(), "{method} {path} was left undone");
        }
    }
}
