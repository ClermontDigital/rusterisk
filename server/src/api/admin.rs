use std::time::SystemTime;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};

use super::{AppState, Body, NewCredentials, Outcome, error::ApiError, to_the_end};
use crate::{
    ami::Status,
    db::{Caller, DbError, Device, Extension},
    time::rfc3339,
    types::{
        DeviceName, DeviceUsername, DisplayName, ExtensionNumber, PairingCode, Platform, REALM,
        SecretHash,
    },
};

#[derive(Serialize)]
pub struct StatusView {
    asterisk: &'static str,
    pending_changes: bool,
    pending: Option<PendingView>,
    push: PushView,
    mail: &'static str,
    voicemail: VoicemailView,
    ignored_settings: Vec<&'static str>,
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

#[derive(Serialize)]
struct PendingView {
    since: String,
    reason: &'static str,
}

pub async fn status(State(state): State<AppState>) -> Json<StatusView> {
    let asterisk = match *state.asterisk.borrow() {
        Status::Connected => "connected",
        Status::Unreachable => "unreachable",
    };
    let pending = state.applier.pending().map(|pending| PendingView {
        since: rfc3339(pending.since),
        reason: pending.reason,
    });
    let voicemail = state.voicemail.health();
    Json(StatusView {
        asterisk,
        pending_changes: pending.is_some(),
        pending,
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
        ignored_settings: state.ignored_settings.clone(),
    })
}

#[derive(Serialize)]
pub struct ExtensionView {
    number: String,
    name: String,
    devices: Vec<DeviceView>,
    nearly_full: bool,
}

/// Leaves the digest out: it is as good as the password.
#[derive(Serialize)]
struct DeviceView {
    username: String,
    kind: &'static str,
    name: Option<String>,
    platform: Option<&'static str>,
    created_at: String,
}

impl From<Extension> for ExtensionView {
    fn from(extension: Extension) -> Self {
        Self {
            number: extension.number.to_string(),
            name: extension.name.to_string(),
            devices: extension.devices.iter().map(DeviceView::from).collect(),
            nearly_full: extension.nearly_full,
        }
    }
}

impl From<&Device> for DeviceView {
    fn from(device: &Device) -> Self {
        Self {
            username: device.username.to_string(),
            kind: device.kind.as_str(),
            name: device.name.as_ref().map(DeviceName::to_string),
            platform: device.platform.map(Platform::as_str),
            created_at: rfc3339(device.created_at),
        }
    }
}

pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<ExtensionView>>, ApiError> {
    let stored = state.db.extensions().await?;
    Ok(Json(
        stored.extensions.into_iter().map(Into::into).collect(),
    ))
}

#[derive(Deserialize)]
pub struct CreateExtension {
    number: String,
    name: String,
}

#[derive(Serialize)]
pub struct CreatedExtension {
    number: String,
    name: String,
    device: DeskCredentials,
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
    Body(body): Body<CreateExtension>,
) -> Result<(StatusCode, Json<CreatedExtension>), ApiError> {
    let number = ExtensionNumber::parse_new(&body.number)?;
    let name = DisplayName::parse(&body.name)?;
    let desk = NewCredentials::generate();
    to_the_end(async move {
        state
            .db
            .create_extension(&caller, &number, &name, (&desk).into())
            .await
            .map_err(|error| match error {
                DbError::AlreadyExists => ApiError::EXTENSION_EXISTS,
                other => other.into(),
            })?;
        let applied = state.applier.apply().await;
        let created = CreatedExtension {
            number: number.to_string(),
            name: name.to_string(),
            device: desk.into(),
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
) -> Result<Json<Outcome>, ApiError> {
    let number = existing_number(&number)?;
    to_the_end(async move {
        state.db.delete_extension(&caller, &number).await?;
        Ok(state.tell_asterisk().await)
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
        Ok(state.tell_asterisk().await)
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
    caller: Caller,
    Path(number): Path<String>,
) -> Result<(StatusCode, Json<AddedDeskPhone>), ApiError> {
    let number = existing_number(&number)?;
    let desk = NewCredentials::generate();
    to_the_end(async move {
        state
            .db
            .add_desk_phone(&caller, &number, (&desk).into())
            .await?;
        let applied = state.applier.apply().await;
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
    caller: Caller,
    Path(number): Path<String>,
) -> Result<(StatusCode, Json<NewPairingCode>), ApiError> {
    let number = existing_number(&number)?;
    if state.ws_url.is_none() {
        return Err(ApiError::NO_APP_ADDRESS);
    }
    let code = PairingCode::generate();
    let expires_at = SystemTime::now() + state.pairing_code_life;
    state
        .db
        .create_pairing_code(&caller, &number, &SecretHash::of(code.expose()), expires_at)
        .await?;
    let created = NewPairingCode {
        code: code.expose().to_owned(),
        expires_at: rfc3339(expires_at),
    };
    Ok((StatusCode::CREATED, Json(created)))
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
    let username = DeviceUsername::parse(&username).map_err(|_| ApiError::NOT_FOUND)?;
    to_the_end(async move {
        state.db.delete_device(&caller, &username).await?;
        Ok(state.tell_asterisk().await)
    })
    .await
}
