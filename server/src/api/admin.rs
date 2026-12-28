use std::time::SystemTime;

use ::types::{
    FullNumber, OfficeId,
    limits::{BROKEN_ROWS_TOLD, SECOND_PLACES_TOLD},
};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use link::{EmergencyState, EngineStatus};
use serde::{Deserialize, Serialize};

use super::{
    AppState, Body, NewCredentials, Outcome,
    credentials::{AskedIfNeeded, NoFields},
    error::{ApiError, Detailed},
    even_null,
    groups::{Numbers, TargetView},
    lines::{minutes, ready_offices},
    to_the_end,
};
use crate::{
    db::{
        Caller, Db, DbError, Device, Extension, Line, Newcomer, NobodyRings, Office, Removed, Then,
    },
    time::rfc3339,
    types::{
        DeviceId, DeviceName, DisplayName, ExtensionNumber, PairingCode, Platform, REALM,
        SecretHash, kind_name,
    },
    voicemail::VoicemailState,
    warnings::free_percent,
};

#[derive(Serialize)]
pub struct StatusView {
    engine: &'static str,
    /// Why the server and the engine do not work together. Null when they do.
    engine_trouble: Option<TroubleView>,
    /// Null while nobody knows.
    engine_status: Option<EngineView>,
    /// What a call to emergency services would find, for each office. Null while nobody knows.
    emergency: Option<Vec<OfficeView>>,
    pending_changes: bool,
    pending: Option<PendingView>,
    /// The engine has failed with the newest site, and uses another one.
    set_aside: Option<SetAsideView>,
    /// The database is older than what the engine knows. No page can end this.
    older_copy: Option<OlderCopyView>,
    /// Those that are signed in all the same, because the engine does not have the newest site.
    /// Null while nobody knows.
    removed_phones: Option<Vec<RemovedView>>,
    /// Desk phones that sign in from two places, so that two of them may have one password. Null
    /// while nobody knows.
    second_places: Option<Vec<SecondPlaceView>>,
    /// Whether what the engine writes down about calls gets into the database.
    journal: &'static str,
    push: PushView,
    mail: &'static str,
    voicemail: VoicemailView,
    disk: DiskView,
    ignored_settings: Vec<&'static str>,
    /// The lines with a password that nobody can read any more. Null while nobody knows.
    line_password: Option<Vec<LineNameView>>,
    /// The lines whose extension for calls back from emergency services has no phone. Null while
    /// nobody knows.
    callback_without_phone: Option<Vec<NobodyRingsView>>,
    /// What the engine was not told, because it is not right.
    problems: Vec<ProblemView>,
}

#[derive(Serialize)]
struct TroubleView {
    kind: &'static str,
    reason: String,
}

/// What the engine says about itself.
#[derive(Serialize)]
struct EngineView {
    version: String,
    /// Whether apps can connect to it.
    takes_apps: bool,
    /// Legs of ordinary calls, and legs of calls to emergency services. Each leg is in only one of
    /// the two numbers, so there are as many as both together.
    legs: u16,
    emergency_legs: u16,
    /// How many are signed in.
    phones: usize,
    memory_kb: u32,
    /// How long processors have worked for it since it started.
    processor_ms: u64,
    warnings: Vec<String>,
    /// Who sends most from outside the local networks without being let in.
    dropped: Vec<DroppedView>,
}

#[derive(Serialize)]
struct DroppedView {
    address: String,
    times: u32,
}

#[derive(Serialize)]
struct OfficeView {
    office: u32,
    /// Null if the engine has an office that the database does not.
    name: Option<String>,
    state: &'static str,
    /// Whether nothing is missing on the line that a call from there takes first.
    ready: bool,
}

#[derive(Serialize)]
struct SetAsideView {
    since: String,
    in_use: &'static str,
    /// Null when the engine has set it aside itself.
    again_at: Option<String>,
}

#[derive(Serialize)]
struct OlderCopyView {
    since: String,
}

#[derive(Serialize)]
struct RemovedView {
    username: String,
    /// Whose it was, if the audit record still says so.
    extension: Option<String>,
}

#[derive(Serialize)]
struct SecondPlaceView {
    username: String,
    extension: String,
    address: String,
    also_at: String,
}

#[derive(Serialize)]
struct LineNameView {
    id: u32,
    name: String,
}

impl From<Line> for LineNameView {
    fn from(line: Line) -> Self {
        Self {
            id: line.id.0,
            name: line.name.to_string(),
        }
    }
}

#[derive(Serialize)]
struct NobodyRingsView {
    id: u32,
    name: String,
    extension: String,
}

impl From<NobodyRings> for NobodyRingsView {
    fn from(it: NobodyRings) -> Self {
        Self {
            id: it.line.0,
            name: it.name,
            extension: it.extension,
        }
    }
}

#[derive(Serialize)]
struct ProblemView {
    /// Such as `extension 101`.
    row: String,
    rule: String,
}

#[derive(Serialize)]
struct PushView {
    apns: &'static str,
    fcm: &'static str,
}

#[derive(Serialize)]
struct VoicemailView {
    state: &'static str,
    bytes: u64,
    limit: u64,
}

/// The one with the data of the server.
#[derive(Serialize)]
struct DiskView {
    /// Null if nobody can say.
    free_percent: Option<u8>,
}

#[derive(Serialize)]
struct PendingView {
    since: String,
    reason: String,
    state: &'static str,
}

impl From<&EngineStatus> for EngineView {
    fn from(status: &EngineStatus) -> Self {
        let dropped = status.dropped.iter();
        Self {
            version: status.version.to_string(),
            takes_apps: status.takes_apps,
            legs: status.legs,
            emergency_legs: status.emergency_legs,
            phones: status.phones.len(),
            memory_kb: status.memory_kb,
            processor_ms: status.processor_ms,
            warnings: status.warnings.iter().map(ToString::to_string).collect(),
            dropped: dropped
                .map(|(address, times)| DroppedView {
                    address: address.to_string(),
                    times: *times,
                })
                .collect(),
        }
    }
}

impl From<Removed> for RemovedView {
    fn from(phone: Removed) -> Self {
        Self {
            username: phone.device.to_string(),
            extension: phone.extension.map(|number| number.to_string()),
        }
    }
}

/// In the order of the engine. One that was removed is among the removed phones.
async fn second_places(status: &EngineStatus, db: &Db) -> Result<Vec<SecondPlaceView>, DbError> {
    let phones = status.phones.iter();
    let phones: Vec<_> = phones
        .filter_map(|phone| Some((phone, phone.also_at?)))
        .take(SECOND_PLACES_TOLD)
        .collect();
    let devices = phones.iter().map(|(phone, _)| phone.device.clone());
    let numbers = db.numbers_of(&devices.collect::<Vec<_>>()).await?;
    let places = phones.into_iter().filter_map(|(phone, also_at)| {
        Some(SecondPlaceView {
            username: phone.device.to_string(),
            extension: numbers.get(&phone.device)?.to_string(),
            address: phone.address.ip().to_string(),
            also_at: also_at.to_string(),
        })
    });
    Ok(places.collect())
}

fn emergency(status: &EngineStatus, known: &[Office], ready: &[OfficeId]) -> Vec<OfficeView> {
    let name = |id| known.iter().find(|office| office.id == id);
    let offices = status.offices.iter().map(|office| OfficeView {
        office: office.office.0,
        name: name(office.office).map(|office| office.name.to_string()),
        state: match office.emergency {
            EmergencyState::LineAnswers => "line_answers",
            EmergencyState::OtherOffice => "other_office",
            EmergencyState::NoTrunkAnswers => "no_line_answers",
            EmergencyState::NoRoute => "no_route",
        },
        ready: ready.contains(&office.office),
    });
    offices.collect()
}

pub async fn status(State(state): State<AppState>) -> Result<Json<StatusView>, ApiError> {
    let engine = if state.engine.is_connected() {
        "connected"
    } else {
        "unreachable"
    };
    let engine_trouble = state.engine.link_trouble().map(|trouble| TroubleView {
        kind: trouble.kind,
        reason: trouble.reason.into_owned(),
    });
    let pending = state.engine.pending().map(|pending| PendingView {
        since: rfc3339(pending.since),
        reason: pending.reason.into_owned(),
        state: if pending.is_in_use {
            "not_saved"
        } else {
            "not_applied"
        },
    });
    let status = state.engine.status();
    let set_aside = state.engine.set_aside().map(|aside| SetAsideView {
        since: rfc3339(aside.since),
        in_use: aside.in_use.as_str(),
        again_at: aside.again_at.map(rfc3339),
    });
    let older_copy = state.db.older_copy().await?;
    let older_copy = older_copy.map(|since| OlderCopyView {
        since: rfc3339(since),
    });
    let removed_phones = match &status {
        // What the engine has said last can be from before the last change.
        _ if pending.is_none() => Some(Vec::new()),
        Some(status) => {
            let signed_in = status.phones.iter().map(|phone| phone.device.clone());
            let signed_in: Vec<_> = signed_in.collect();
            let removed = state.db.removed_among(&signed_in).await.ok();
            removed.map(|phones| phones.into_iter().map(RemovedView::from).collect())
        }
        None => None,
    };
    let second_places = match &status {
        Some(status) => second_places(status, &state.db).await.ok(),
        None => None,
    };
    // What a call for help would find is said in any case.
    let offices = state.db.offices().await.unwrap_or_default();
    let stored = state.db.stored().await.ok();
    let ready = stored.map(|stored| ready_offices(&state, &stored));
    let ready = ready.unwrap_or_default();
    let lines = state.db.lines_without_password().await.ok();
    let line_password = lines.map(|lines| lines.into_iter().map(LineNameView::from).collect());
    let nobody_rings = state.db.callbacks_without_phone().await.ok();
    let callback_without_phone =
        nobody_rings.map(|lines| lines.into_iter().map(NobodyRingsView::from).collect());
    let mut voicemail = state.voicemail.health();
    if state.engine.takes_messages() == Some(false) {
        voicemail.state = VoicemailState::Off;
    }
    let problems = state.engine.problems().into_iter();
    let problems = problems.take(BROKEN_ROWS_TOLD).map(|broken| ProblemView {
        row: broken.row.into(),
        rule: broken.rule.into(),
    });
    Ok(Json(StatusView {
        engine,
        engine_trouble,
        engine_status: status.as_deref().map(EngineView::from),
        emergency: status
            .as_deref()
            .map(|status| emergency(status, &offices, &ready)),
        pending_changes: pending.is_some(),
        pending,
        set_aside,
        older_copy,
        removed_phones,
        second_places,
        journal: if state.engine.saves_journal() {
            "ready"
        } else {
            "failing"
        },
        push: PushView {
            apns: state.pusher.apple().as_str(),
            fcm: state.pusher.google().as_str(),
        },
        mail: state.mailer.state().as_str(),
        voicemail: VoicemailView {
            state: voicemail.state.as_str(),
            bytes: voicemail.bytes,
            limit: state.voicemail.rules().space,
        },
        disk: DiskView {
            free_percent: free_percent(&state.data_dir).await,
        },
        ignored_settings: state.ignored_settings.clone(),
        line_password,
        callback_without_phone,
        problems: problems.collect(),
    }))
}

/// Gives the engine a site again that it has set aside. If it fails again, calls end.
pub async fn try_site_again(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<Outcome>, ApiError> {
    to_the_end(async move {
        state.db.try_site_again(&caller).await?;
        Ok(state.tell_engine().await)
    })
    .await
}

#[derive(Serialize)]
pub struct ExtensionView {
    number: String,
    name: String,
    devices: Vec<DeviceView>,
    nearly_full: bool,
    /// How many messages nobody has heard. Only for the connection of another system that may
    /// hear them, so that it need not ask for each of its people.
    #[serde(skip_serializing_if = "Option::is_none")]
    new_messages: Option<u32>,
    /// How long the phones ring.
    seconds: u8,
    /// Where a call goes that nobody has taken by then. Null: it ends.
    next: Option<TargetView>,
    /// What people see whom it calls. Null: the main number of the line.
    shows: Option<String>,
    /// For calls to the outside in 24 hours. Null: as many as everybody has.
    minutes_a_day: Option<u32>,
    /// The ID of the connection of another system whose extension this is. Null: it belongs to
    /// the administrators alone.
    connection: Option<u32>,
}

/// Leaves the digest out: it is as good as the password.
#[derive(Serialize)]
struct DeviceView {
    username: String,
    kind: &'static str,
    name: Option<String>,
    platform: Option<&'static str>,
    /// Where a desk phone stands, if somebody has said it.
    office: Option<u32>,
    created_at: String,
}

impl ExtensionView {
    fn of(extension: Extension, numbers: &Numbers, hears_messages: bool) -> Self {
        // Whoever may get a ticket may listen. Without a page there is no list behind the count.
        let is_page = |device: &Device| device.kind == ::types::DeviceKind::Browser;
        let hears_messages = hears_messages && extension.devices.iter().any(is_page);
        Self {
            number: extension.number.to_string(),
            name: extension.name.to_string(),
            devices: extension.devices.iter().map(DeviceView::from).collect(),
            nearly_full: extension.nearly_full,
            new_messages: hears_messages.then_some(extension.new_messages),
            seconds: extension.seconds.get(),
            next: extension.then.and_then(|then| numbers.target(then)),
            shows: extension.shows.as_ref().map(FullNumber::to_string),
            minutes_a_day: extension.minutes_a_day,
            connection: extension.owner.map(|owner| owner.0),
        }
    }
}

impl From<&Device> for DeviceView {
    fn from(device: &Device) -> Self {
        Self {
            username: device.username.to_string(),
            kind: kind_name(device.kind),
            name: device.name.as_ref().map(DeviceName::to_string),
            platform: device.platform.map(Platform::as_str),
            office: device.office.map(|id| id.0),
            created_at: rfc3339(device.created_at),
        }
    }
}

/// All of them. For the connection of another system, there are only its own.
pub async fn list(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<Vec<ExtensionView>>, ApiError> {
    let mut extensions = state.db.stored().await?.extensions;
    let own = caller.who.connection();
    if own.is_some() {
        // Nothing else is there for it, also not as the place where the calls of its own go next:
        // no group, and no extension of somebody else, because `Numbers` then knows none.
        extensions.retain(|extension| extension.owner == own);
        let thens = extensions.iter_mut().map(|extension| &mut extension.then);
        for then in thens.filter(|then| matches!(then, Some(Then::Group(_)))) {
            *then = None;
        }
    }
    let numbers = Numbers::of(&extensions);
    let extensions = extensions.into_iter();
    let hears = caller.who.hears_messages();
    let extensions = extensions.map(|extension| ExtensionView::of(extension, &numbers, hears));
    Ok(Json(extensions.collect()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateExtension {
    number: String,
    name: String,
    /// For calls to the outside in 24 hours. Null: as many as everybody has. If it is not there,
    /// the extension calls nobody outside once there are limits for that.
    #[serde(default, deserialize_with = "even_null")]
    minutes_a_day: Option<Option<i64>>,
    /// Where the desk phone stands, if somebody knows.
    office: Option<u32>,
    /// False: it has no phone at first. The connection of another system gets no other.
    desk_phone: Option<bool>,
}

/// A desk phone needs no more than this.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddDeskPhone {
    office: Option<u32>,
}

#[derive(Serialize)]
pub struct CreatedExtension {
    number: String,
    name: String,
    /// Null if it has no desk phone.
    device: Option<DeskCredentials>,
    applied: bool,
}

#[derive(Serialize)]
struct DeskCredentials {
    username: String,
    password: String,
    realm: &'static str,
}

impl From<NewCredentials> for DeskCredentials {
    fn from(desk: NewCredentials) -> Self {
        Self {
            username: desk.username.to_string(),
            password: desk.password.expose().to_owned(),
            realm: REALM,
        }
    }
}

pub async fn create(
    State(state): State<AppState>,
    caller: Caller,
    asked: AskedIfNeeded<CreateExtension>,
) -> Result<(StatusCode, Json<CreatedExtension>), Detailed> {
    let fields = asked.fields;
    let number = ExtensionNumber::parse_new(&fields.number).map_err(ApiError::from)?;
    let name = DisplayName::parse(&fields.name).map_err(ApiError::from)?;
    let own = |own: Option<i64>| own.map(|own| minutes("minutes_a_day", own)).transpose();
    let minutes_a_day = fields.minutes_a_day.map(own).transpose()?;
    // Another system has no desk phones, and does not say how long its people call outside.
    let of_connection = caller.who.connection().is_some();
    let wants_desk = fields.desk_phone.unwrap_or(!of_connection);
    if of_connection && (wants_desk || minutes_a_day.is_some()) {
        return Err(ApiError::NO_RIGHT.into());
    }
    if !wants_desk && fields.office.is_some() {
        return Err(ApiError::INVALID_FIELDS.into());
    }
    let desk = wants_desk.then(NewCredentials::generate);
    to_the_end(async move {
        let new = Newcomer::Extension {
            number: number.clone(),
            name: name.clone(),
            desk: desk.as_ref().map(|desk| desk.phone(fields.office)),
            minutes_a_day,
        };
        asked.confirmation.let_in(&state, new).await?;
        let username = desk.as_ref().map(|desk| &desk.username);
        let applied = state.engine.apply_to(&number, username).await;
        let created = CreatedExtension {
            number: number.to_string(),
            name: name.to_string(),
            device: desk.map(DeskCredentials::from),
            applied,
        };
        Ok((StatusCode::CREATED, Json(created)))
    })
    .await
}

/// A number that breaks the rules cannot exist, so it is not found.
pub fn existing_number(number: &str) -> Result<ExtensionNumber, ApiError> {
    ExtensionNumber::parse(number).map_err(|_| ApiError::NOT_FOUND)
}

pub async fn delete(
    State(state): State<AppState>,
    caller: Caller,
    Path(number): Path<String>,
) -> Result<Json<Outcome>, Detailed> {
    let number = existing_number(&number)?;
    to_the_end(async move {
        state.db.delete_extension(&caller, &number).await?;
        state.voicemail.look_soon();
        Ok(state.tell_engine().await)
    })
    .await
}

#[derive(Deserialize)]
pub struct RenameExtension {
    name: String,
}

pub async fn rename(
    State(state): State<AppState>,
    caller: Caller,
    Path(number): Path<String>,
    Body(body): Body<RenameExtension>,
) -> Result<Json<Outcome>, ApiError> {
    let number = existing_number(&number)?;
    let name = DisplayName::parse(&body.name)?;
    to_the_end(async move {
        state.db.rename_extension(&caller, &number, &name).await?;
        Ok(state.tell_engine_of(&number).await)
    })
    .await
}

#[derive(Serialize)]
pub struct AddedDeskPhone {
    device: DeskCredentials,
    applied: bool,
}

pub async fn add_desk_phone(
    State(state): State<AppState>,
    Path(number): Path<String>,
    asked: AskedIfNeeded<AddDeskPhone>,
) -> Result<(StatusCode, Json<AddedDeskPhone>), Detailed> {
    let number = existing_number(&number)?;
    let desk = NewCredentials::generate();
    to_the_end(async move {
        let new = Newcomer::DeskPhone {
            number: number.clone(),
            desk: desk.phone(asked.fields.office),
        };
        asked.confirmation.let_in(&state, new).await?;
        let applied = state.engine.apply_to(&number, Some(&desk.username)).await;
        let device = desk.into();
        Ok((
            StatusCode::CREATED,
            Json(AddedDeskPhone { device, applied }),
        ))
    })
    .await
}

#[derive(Serialize)]
pub struct NewPairingCode {
    code: String,
    expires_at: String,
}

pub async fn start_pairing(
    State(state): State<AppState>,
    Path(number): Path<String>,
    asked: AskedIfNeeded<NoFields>,
) -> Result<(StatusCode, Json<NewPairingCode>), Detailed> {
    let number = existing_number(&number)?;
    if state.ws_url.is_none() {
        return Err(ApiError::NO_APP_ADDRESS.into());
    }
    let code = PairingCode::generate();
    let expires_at = SystemTime::now() + state.pairing_code_life;
    let new = Newcomer::PairingCode {
        number,
        code: SecretHash::of(code.expose()),
        expires_at,
    };
    to_the_end(async move {
        asked.confirmation.let_in(&state, new).await?;
        let created = NewPairingCode {
            code: code.expose().to_owned(),
            expires_at: rfc3339(expires_at),
        };
        Ok((StatusCode::CREATED, Json(created)))
    })
    .await
}

#[derive(Deserialize)]
pub struct CancelPairing {
    code: String,
}

/// The code is in the body, because addresses end up in the logs of proxies.
pub async fn cancel_pairing(
    State(state): State<AppState>,
    caller: Caller,
    Path(number): Path<String>,
    Body(body): Body<CancelPairing>,
) -> Result<StatusCode, ApiError> {
    let number = existing_number(&number)?;
    let code = SecretHash::of(&body.code);
    state
        .db
        .cancel_pairing_code(&caller, &number, &code)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn revoke_device(
    State(state): State<AppState>,
    caller: Caller,
    Path(username): Path<String>,
) -> Result<Json<Outcome>, ApiError> {
    let username = DeviceId::parse(&username).map_err(|_| ApiError::NOT_FOUND)?;
    to_the_end(async move {
        state.db.delete_device(&caller, &username).await?;
        Ok(state.tell_engine().await)
    })
    .await
}
