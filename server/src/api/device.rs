use std::time::Instant;

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};

use super::{AppState, Body, NewCredentials, Outcome, access::SignedIn, error::ApiError, to_the_end};
use crate::{
    db::{Caller, DbError, NewMobile},
    types::{DeviceName, DeviceToken, Platform, PushTarget, REALM, SecretHash},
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
    to_the_end(async move {
        let mobile = NewMobile {
            device: (&phone).into(),
            name: &name,
            platform,
            token_hash: &SecretHash::of(token.expose()),
        };
        let (extension, name) =
            state
                .db
                .pair(&code, mobile)
                .await
                .map_err(|error| match error {
                    DbError::NotFound => {
                        state.pair_limit.count_failure(caller.address, Instant::now());
                        ApiError::INVALID_CODE
                    }
                    other => other.into(),
                })?;
        let applied = state.applier.apply().await;
        let paired = Paired {
            device_token: token.expose().to_owned(),
            extension: extension.to_string(),
            name: name.to_string(),
            sip: SipSettings {
                username: phone.username.to_string(),
                password: phone.password.expose().to_owned(),
                realm: REALM,
                ws_url,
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
    state.db.set_push_target(&device, &target).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn sign_out(
    State(state): State<AppState>,
    SignedIn(device): SignedIn,
) -> Result<Json<Outcome>, ApiError> {
    to_the_end(async move {
        state.db.delete_device(&device).await?;
        Ok(state.tell_asterisk().await)
    })
    .await
}
