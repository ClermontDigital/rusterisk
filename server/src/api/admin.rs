use std::time::SystemTime;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};

use super::{AppState, Body, NewCredentials, error::ApiError, to_the_end};
use crate::{
    ami::Status,
    db::{DbError, Device, Extension},
    types::{
        DeviceName, DeviceUsername, DisplayName, ExtensionNumber, PairingCode, Platform, REALM,
        SecretHash,
    },
};

#[derive(Serialize)]
pub struct StatusView {
    asterisk: &'static str,
    pending_changes: bool,
}

pub async fn status(State(state): State<AppState>) -> Json<StatusView> {
    let asterisk = match *state.asterisk.borrow() {
        Status::Connected => "connected",
        Status::Unreachable => "unreachable",
    };
    Json(StatusView {
        asterisk,
        pending_changes: state.applier.pending(),
    })
}

#[derive(Serialize)]
pub struct ExtensionView {
    number: String,
    name: String,
    devices: Vec<DeviceView>,
}

/// Leaves the digest out: it is as good as the password.
#[derive(Serialize)]
struct DeviceView {
    username: String,
    kind: &'static str,
    name: Option<String>,
    platform: Option<&'static str>,
}

impl From<Extension> for ExtensionView {
    fn from(extension: Extension) -> Self {
        Self {
            number: extension.number.to_string(),
            name: extension.name.to_string(),
            devices: extension.devices.iter().map(DeviceView::from).collect(),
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
        }
    }
}

pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<ExtensionView>>, ApiError> {
    let stored = state.db.extensions().await?;
    Ok(Json(stored.extensions.into_iter().map(Into::into).collect()))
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

pub async fn create(
    State(state): State<AppState>,
    Body(body): Body<CreateExtension>,
) -> Result<(StatusCode, Json<CreatedExtension>), ApiError> {
    let number = ExtensionNumber::parse_new(&body.number)?;
    let name = DisplayName::parse(&body.name)?;
    let desk = NewCredentials::generate();
    to_the_end(async move {
        state
            .db
            .create_extension(&number, &name, (&desk).into())
            .await
            .map_err(|error| match error {
                DbError::AlreadyExists => ApiError::EXTENSION_EXISTS,
                other => other.into(),
            })?;
        let applied = state.applier.apply().await;
        let created = CreatedExtension {
            number: number.to_string(),
            name: name.to_string(),
            device: DeskCredentials {
                username: desk.username.to_string(),
                password: desk.password.expose().to_owned(),
                realm: REALM,
            },
            applied,
        };
        Ok((StatusCode::CREATED, Json(created)))
    })
    .await
}

/// A number that breaks the rules cannot exist, so it is not found.
fn existing_number(number: &str) -> Result<ExtensionNumber, ApiError> {
    ExtensionNumber::parse(number).map_err(|_| ApiError::NOT_FOUND)
}

pub async fn delete(
    State(state): State<AppState>,
    Path(number): Path<String>,
) -> Result<StatusCode, ApiError> {
    let number = existing_number(&number)?;
    to_the_end(async move {
        state.db.delete_extension(&number).await?;
        state.applier.apply().await;
        Ok(StatusCode::NO_CONTENT)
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
) -> Result<(StatusCode, Json<NewPairingCode>), ApiError> {
    let number = existing_number(&number)?;
    if state.ws_url.is_none() {
        return Err(ApiError::NO_APP_ADDRESS);
    }
    let code = PairingCode::generate();
    let expires_at = SystemTime::now() + state.pairing_code_life;
    state
        .db
        .create_pairing_code(&number, &SecretHash::of(code.expose()), expires_at)
        .await?;
    let created = NewPairingCode {
        code: code.expose().to_owned(),
        expires_at: humantime::format_rfc3339_seconds(expires_at).to_string(),
    };
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn revoke_device(
    State(state): State<AppState>,
    Path(username): Path<String>,
) -> Result<StatusCode, ApiError> {
    let username = DeviceUsername::parse(&username).map_err(|_| ApiError::NOT_FOUND)?;
    to_the_end(async move {
        state.db.delete_device(&username).await?;
        state.applier.apply().await;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
