//! The people who can sign in.

use std::time::SystemTime;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};

use super::{
    AppState,
    credentials::{Confirmable, Confirmed, Nothing},
    error::ApiError,
};
use crate::{
    db::{Caller, ListedAccount, Session, StoredAccount},
    signin::{SETUP_CODE_LIFE, passwords::Place},
    time::rfc3339,
    types::{AccountName, Password, SetupCode},
};

#[derive(Serialize)]
pub struct AccountView {
    name: String,
    created_at: String,
    last_sign_in_at: Option<String>,
}

impl From<ListedAccount> for AccountView {
    fn from(account: ListedAccount) -> Self {
        Self {
            name: account.name.to_string(),
            created_at: rfc3339(account.created_at),
            last_sign_in_at: account.last_sign_in_at.map(rfc3339),
        }
    }
}

pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<AccountView>>, ApiError> {
    let accounts = state.db.accounts().await?;
    Ok(Json(accounts.into_iter().map(Into::into).collect()))
}

#[derive(Serialize)]
pub struct Offer {
    setup_code: String,
    expires_at: String,
}

pub async fn offer(
    State(state): State<AppState>,
    caller: Caller,
    session: Session,
    Confirmed(Nothing): Confirmed<Nothing>,
) -> Result<(StatusCode, Json<Offer>), ApiError> {
    let code = SetupCode::generate();
    let hash = SetupCode::hash(code.expose());
    let expires_at = SystemTime::now() + SETUP_CODE_LIFE;
    state
        .db
        .offer_account(&caller, &session.account, &hash, expires_at)
        .await?;
    let offer = Offer {
        setup_code: code.expose().to_owned(),
        expires_at: rfc3339(expires_at),
    };
    Ok((StatusCode::CREATED, Json(offer)))
}

pub async fn delete(
    State(state): State<AppState>,
    caller: Caller,
    Path(name): Path<String>,
    Confirmed(Nothing): Confirmed<Nothing>,
) -> Result<StatusCode, ApiError> {
    let name = AccountName::parse(&name).map_err(|_| ApiError::NOT_FOUND)?;
    let checks = state.checks()?;
    let can_sign_in = |account: &StoredAccount, has_codes| checks.can_sign_in(account, has_codes);
    state.db.delete_account(&caller, &name, can_sign_in).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub struct ChangePassword(Password);

#[derive(Deserialize)]
pub struct NewPassword {
    new_password: String,
}

impl Confirmable for ChangePassword {
    type Fields = NewPassword;

    fn check(fields: NewPassword, session: &Session) -> Result<Self, ApiError> {
        let password = Password::choose(&fields.new_password, &session.name)?;
        Ok(Self(password))
    }
}

pub async fn change_password(
    State(state): State<AppState>,
    caller: Caller,
    session: Session,
    Confirmed(ChangePassword(password)): Confirmed<ChangePassword>,
) -> Result<StatusCode, ApiError> {
    let passwords = &state.checks()?.passwords;
    let hash = passwords.hash(Place::Confirmation, &password).await?;
    state.db.set_password(&caller, &session, &hash).await?;
    Ok(StatusCode::NO_CONTENT)
}
