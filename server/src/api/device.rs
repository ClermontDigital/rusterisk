use std::time::Instant;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};

use super::{
    AppState, Body, NewCredentials, Outcome, access::SignedIn, error::ApiError, to_the_end,
};
use crate::{
    db::{Caller, DbError, NewMobile, Refusal},
    types::{
        CallId, ConnectionKey, DeviceName, DeviceToken, Platform, PushTarget, REALM, SecretHash,
    },
    wake::CallState,
};

#[derive(Deserialize)]
pub struct Pair {
    code: String,
    device_name: String,
    platform: String,
}

#[derive(Serialize)]
pub struct Paired {
    device_token: String,
    extension: String,
    name: String,
    sip: SipSettings,
    applied: bool,
}

#[derive(Serialize)]
struct SipSettings {
    username: String,
    password: String,
    realm: &'static str,
    ws_url: String,
    /// What the app has to show when it connects to `ws_url`. It is shown only here.
    connection_key: String,
}

pub async fn pair(
    State(state): State<AppState>,
    caller: Caller,
    Body(body): Body<Pair>,
) -> Result<(StatusCode, Json<Paired>), ApiError> {
    // Checked before the code, so that a mistake here does not use it up.
    let name = DeviceName::parse(&body.device_name)?;
    let platform = Platform::parse(&body.platform)?;
    let code = SecretHash::of(&body.code);
    // A code made before the setting was removed must not be used up for nothing.
    let ws_url = state.ws_url.clone().ok_or(ApiError::NO_APP_ADDRESS)?;
    let phone = NewCredentials::generate();
    let token = DeviceToken::generate();
    let connection_key = ConnectionKey::generate();
    to_the_end(async move {
        let mobile = NewMobile {
            device: (&phone).into(),
            name: &name,
            platform,
            token_hash: &SecretHash::of(token.expose()),
            connection_key: connection_key.hash(),
        };
        let (extension, name) = state
            .db
            .pair(&caller, &code, mobile)
            .await
            .map_err(|error| match error {
                DbError::NotFound => {
                    let address = caller.address;
                    state.pair_limit.count_failure(address, Instant::now());
                    state.record_refusal(Refusal::Pair, address);
                    ApiError::INVALID_CODE
                }
                other => other.into(),
            })?;
        let applied = (state.engine)
            .apply_to(&extension, Some(&phone.username))
            .await;
        let paired = Paired {
            device_token: token.expose().to_owned(),
            extension: extension.to_string(),
            name: name.to_string(),
            sip: SipSettings {
                username: phone.username.to_string(),
                password: phone.password.expose().to_owned(),
                realm: REALM,
                ws_url,
                connection_key: connection_key.expose().to_owned(),
            },
            applied,
        };
        Ok((StatusCode::CREATED, Json(paired)))
    })
    .await
}

#[derive(Deserialize)]
pub struct Push {
    provider: String,
    token: String,
    environment: String,
}

pub async fn set_push_target(
    State(state): State<AppState>,
    SignedIn(device): SignedIn,
    Body(body): Body<Push>,
) -> Result<StatusCode, ApiError> {
    let target = PushTarget::parse(&body.provider, &body.token, &body.environment)?;
    state
        .push_changes
        .take(&device, Instant::now())
        .map_err(ApiError::too_many_attempts)?;
    to_the_end(async move {
        state.db.set_push_target(&device, &target).await?;
        state.engine.update();
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

#[derive(Serialize)]
pub struct CallView {
    state: &'static str,
}

/// The same answer for a call that never was, one that is long over, and one for someone else.
pub async fn call_state(
    State(state): State<AppState>,
    SignedIn(device): SignedIn,
    Path(call): Path<String>,
) -> Result<Json<CallView>, ApiError> {
    let call = CallId::parse(&call).map_err(|_| ApiError::CALL_NOT_FOUND)?;
    let extension = state.db.extension_of(&device).await?;
    let known = extension.and_then(|extension| state.calls.state(&call, &extension));
    let state = match known.ok_or(ApiError::CALL_NOT_FOUND)? {
        CallState::Ringing => "ringing",
        CallState::Answered => "answered",
        CallState::Ended => "ended",
    };
    Ok(Json(CallView { state }))
}

pub async fn sign_out(
    State(state): State<AppState>,
    caller: Caller,
    SignedIn(device): SignedIn,
) -> Result<Json<Outcome>, ApiError> {
    to_the_end(async move {
        state.db.delete_device(&caller, &device).await?;
        Ok(state.tell_engine().await)
    })
    .await
}
