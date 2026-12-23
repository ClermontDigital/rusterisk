//! Checks a password together with a second factor, for signing in and for confirming.

use std::{
    net::IpAddr,
    time::{Instant, SystemTime},
};

use axum::{
    extract::{FromRequest, Request},
    http::{HeaderMap, StatusCode},
};
use serde::{Deserialize, de::DeserializeOwned};
use tracing::error;

use super::{AppState, Body, cookie, error::ApiError};
use crate::{
    db::{Caller, Proof, Refusal, SecondFactor, Session, StoredAccount},
    signin::{
        Checks,
        passwords::Place,
        throttle::{Attempt, Key},
        vault::Vault,
    },
    types::{AccountName, Password, RecoveryCode},
};

/// What someone presents, not checked yet.
#[derive(Deserialize)]
pub struct Credentials {
    password: String,
    totp: Option<String>,
    recovery_code: Option<String>,
}

/// An attempt that was let through and looked at. It is not over until it is settled.
pub struct Checked<'a> {
    state: &'a AppState,
    attempt: Attempt<'a>,
    address: IpAddr,
    account: Option<AccountName>,
    knows_password: bool,
    /// Missing when any part was wrong. The database still has to use it up.
    pub proof: Option<Proof>,
}

/// Everything here happens whether or not there is such an account, so that the time it takes says
/// nothing about that. An error means that the attempt came too early, or makes no sense.
pub async fn check<'a>(
    state: &'a AppState,
    address: IpAddr,
    headers: &HeaderMap,
    signed_in: Option<&Session>,
    name: Option<&AccountName>,
    presented: &Credentials,
) -> Result<Checked<'a>, ApiError> {
    if presented.totp.is_some() == presented.recovery_code.is_some() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_body",
            "Send either \"totp\" or \"recovery_code\".",
        ));
    }
    let account = match name {
        Some(name) => state.db.stored_account(name).await?,
        None => None,
    };
    let id = account.as_ref().map(|account| &account.id);

    let browser = cookie::read(headers, cookie::BROWSER);
    let browser = match browser {
        Some(browser) if state.db.knows_browser(&browser, id).await? => Some(browser),
        _ => None,
    };
    let (place, keys) = match (&browser, signed_in) {
        (Some(browser), Some(_)) => (Place::Confirmation, vec![Key::browser(browser)]),
        (Some(browser), None) => (Place::KnownBrowser, vec![Key::browser(browser)]),
        (None, signed_in) => {
            let place = signed_in.map_or(Place::Stranger, |_| Place::Confirmation);
            let mut keys = vec![Key::address(address)];
            keys.extend(name.cloned().map(Key::Name));
            (place, keys)
        }
    };
    // Counted before the check, so that many at once gain nothing.
    let attempt = state.sign_in.throttle.attempt(keys, Instant::now());
    let attempt = attempt.map_err(ApiError::too_many_attempts)?;

    let Checks { passwords, vault } = state.checks()?;
    let second = match (&presented.totp, &presented.recovery_code) {
        (Some(code), _) => account
            .as_ref()
            .and_then(|account| authenticator_step(vault, account, code))
            .map(SecondFactor::Totp),
        (None, code) => {
            let code = RecoveryCode::hash(code.as_deref().unwrap_or_default());
            let exists = state.db.has_recovery_code(id, &code).await?;
            exists.then_some(SecondFactor::RecoveryCode(code))
        }
    };
    let password = Password::presented(&presented.password);
    let stored = account
        .as_ref()
        .map(|account| account.password_hash.as_str());
    let is_right = passwords.verify(place, &password, stored).await?;

    let name = account.as_ref().map(|account| account.name.clone());
    let proof = match (is_right, second, account) {
        (true, Some(second), Some(account)) => Some(Proof {
            account: account.id,
            name: account.name,
            password_hash: account.password_hash,
            sealed_totp: account.sealed_totp,
            second,
        }),
        _ => None,
    };
    Ok(Checked {
        state,
        attempt,
        address,
        account: name,
        knows_password: is_right,
        proof,
    })
}

fn authenticator_step(vault: &Vault, account: &StoredAccount, code: &str) -> Option<i64> {
    let secret = vault.open(&account.id, &account.sealed_totp);
    if secret.is_none() {
        error!(account = %account.name, "cannot read an authenticator secret. Is totp-key the right file?");
    }
    secret?.step(code, SystemTime::now())
}

impl Checked<'_> {
    /// Ends the attempt. A wrong one goes on counting and is recorded.
    pub fn settle(self, was_right: bool, refusal: Refusal) {
        if was_right {
            self.attempt.was_right();
        } else {
            let refusal = match refusal {
                Refusal::SignIn if self.knows_password => Refusal::SecondFactor,
                other => other,
            };
            self.state
                .record_refusal_for(refusal, self.address, self.account);
        }
    }
}

/// The body of a confirmed route, once the person has proved again who they are.
pub struct Confirmed<T>(pub T);

/// What such a body holds besides the confirmation.
pub trait Confirmable: Sized + Send {
    type Fields: DeserializeOwned + Send;

    /// Checked before the confirmation, so that a mistake here does not use a code up.
    fn check(fields: Self::Fields, session: &Session) -> Result<Self, ApiError>;
}

#[derive(Deserialize)]
struct Envelope<F> {
    confirm: Option<Credentials>,
    #[serde(flatten)]
    fields: F,
}

impl<T: Confirmable> FromRequest<AppState> for Confirmed<T> {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &AppState) -> Result<Self, ApiError> {
        let session = request.extensions().get::<Session>().cloned();
        let session = session.ok_or(ApiError::NEEDS_ACCOUNT)?;
        let caller = request.extensions().get::<Caller>().cloned();
        let caller = caller.ok_or(ApiError::INTERNAL)?;
        let headers = request.headers().clone();
        let Body(envelope) = Body::<Envelope<T::Fields>>::from_request(request, state).await?;
        let checked = T::check(envelope.fields, &session)?;
        // Nobody has guessed anything yet.
        let confirm = envelope.confirm.ok_or(ApiError::CONFIRM_FAILED)?;

        let (signed_in, name) = (Some(&session), Some(&session.name));
        let attempt = check(state, caller.address, &headers, signed_in, name, &confirm).await?;
        let was_right = match &attempt.proof {
            Some(proof) => state.db.confirm(&caller, proof, &session.id).await?,
            None => false,
        };
        attempt.settle(was_right, Refusal::Confirm);
        if was_right {
            Ok(Self(checked))
        } else if state.db.count_wrong_confirmation(&session.id).await? {
            Err(ApiError::UNAUTHORIZED)
        } else {
            Err(ApiError::CONFIRM_FAILED)
        }
    }
}

/// For a route that takes nothing but the confirmation.
pub struct Nothing;

#[derive(Deserialize)]
pub struct NoFields {}

impl Confirmable for Nothing {
    type Fields = NoFields;

    fn check(_: NoFields, _: &Session) -> Result<Self, ApiError> {
        Ok(Self)
    }
}
