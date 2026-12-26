//! Checks a password together with a second factor, for signing in and for confirming.

use std::{
    net::IpAddr,
    time::{Instant, SystemTime},
};

use axum::{
    body::HttpBody,
    extract::{FromRequest, Request},
    http::{HeaderMap, HeaderValue, StatusCode, header::CONTENT_TYPE},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use tracing::error;

use super::{
    AppState, Body, cookie,
    error::{ApiError, Detailed},
};
use crate::{
    db::{
        Caller, Change, Changed, Made, Newcomer, Proof, Refusal, Saved, SecondFactor, Session,
        StoredAccount,
    },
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
    let Checks { passwords, vault } = state.checks()?;
    // First, so that whoever is refused here has not used up a try.
    let turn = passwords.turn(place).ok_or(ApiError::TOO_MANY_SIGN_INS)?;
    // Counted before the check, so that many at once gain nothing.
    let attempt = state.sign_in.throttle.attempt(keys, Instant::now());
    let attempt = attempt.map_err(ApiError::too_many_attempts)?;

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
    let is_right = passwords.verify(turn, &password, stored).await?;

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

    /// For one that was right, when what it was for cannot be done. It costs nothing.
    fn take_back(self) {
        self.attempt.take_back();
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
        } else {
            Err(wrong_confirmation(state, &session).await)
        }
    }
}

async fn wrong_confirmation(state: &AppState, session: &Session) -> ApiError {
    match state.db.count_wrong_confirmation(&session.id).await {
        Ok(true) => ApiError::UNAUTHORIZED,
        Ok(false) => ApiError::CONFIRM_FAILED,
        Err(error) => error.into(),
    }
}

/// The body of a route that tries the change first and says what is wrong with it. Only then it
/// asks for the confirmation.
pub struct Asked<F> {
    /// They have to refuse whatever they do not know.
    pub fields: F,
    pub confirmation: Confirmation,
}

/// The same for a change that needs a confirmation only sometimes. So the admin token is enough
/// for it, and so is no body at all if there are no fields.
pub struct AskedIfNeeded<F> {
    pub fields: F,
    pub confirmation: Confirmation,
}

/// Whoever is asking, with what they have sent as a confirmation. Nobody has looked at that yet.
pub struct Confirmation {
    /// Missing if they have used the admin token.
    session: Option<Session>,
    caller: Caller,
    headers: HeaderMap,
    presented: Option<Credentials>,
}

impl<F: DeserializeOwned> FromRequest<AppState> for Asked<F> {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &AppState) -> Result<Self, ApiError> {
        if request.extensions().get::<Session>().is_none() {
            return Err(ApiError::NEEDS_ACCOUNT);
        }
        let (fields, confirmation) = Confirmation::apart(request, state).await?;
        Ok(Self {
            fields,
            confirmation,
        })
    }
}

impl<F: DeserializeOwned> FromRequest<AppState> for AskedIfNeeded<F> {
    type Rejection = ApiError;

    async fn from_request(mut request: Request, state: &AppState) -> Result<Self, ApiError> {
        let needs_none = F::deserialize(Value::Object(Map::new())).is_ok();
        if needs_none && request.body().is_end_stream() {
            let json = HeaderValue::from_static("application/json");
            request.headers_mut().insert(CONTENT_TYPE, json);
            *request.body_mut() = "{}".into();
        }
        let (fields, confirmation) = Confirmation::apart(request, state).await?;
        Ok(Self {
            fields,
            confirmation,
        })
    }
}

impl Confirmation {
    /// Takes the confirmation out of the body, and reads the rest.
    async fn apart<F: DeserializeOwned>(
        request: Request,
        state: &AppState,
    ) -> Result<(F, Self), ApiError> {
        let session = request.extensions().get::<Session>().cloned();
        let caller = request.extensions().get::<Caller>().cloned();
        let caller = caller.ok_or(ApiError::INTERNAL)?;
        let headers = request.headers().clone();
        let Body(mut fields) = Body::<Map<String, Value>>::from_request(request, state).await?;
        let presented = fields.remove("confirm").unwrap_or_default();
        let invalid = |_| ApiError::INVALID_FIELDS;
        let confirmation = Self {
            session,
            caller,
            headers,
            presented: Deserialize::deserialize(presented).map_err(invalid)?,
        };
        let fields = F::deserialize(Value::Object(fields)).map_err(invalid)?;
        Ok((fields, confirmation))
    }

    fn session(&self) -> Result<&Session, ApiError> {
        self.session.as_ref().ok_or(ApiError::NEEDS_ACCOUNT)
    }

    /// Lets somebody in. If they can call people outside then, whoever is asking has to prove again
    /// who they are. Otherwise nobody looks at what they have sent for that.
    pub async fn let_in(self, state: &AppState, newcomer: Newcomer) -> Result<(), Detailed> {
        self.make_if_needed(state, &Change::Newcomer(newcomer))
            .await
    }

    /// Makes a change that needs a confirmation only sometimes. If it needs one, whoever is asking
    /// has to prove again who they are.
    pub async fn make_if_needed(self, state: &AppState, change: &Change) -> Result<(), Detailed> {
        match state.db.make_unconfirmed(&self.caller, change).await? {
            None => Ok(()),
            Some(changed) => self.prove(state, change, &changed).await.map(drop),
        }
    }

    /// Makes this change, once the person has proved again who they are. Gives what a new line was
    /// given.
    pub async fn save(self, state: &AppState, change: &Change) -> Result<Option<Made>, Detailed> {
        // First, so that a mistake costs no code, and says nothing about one that is wrong.
        let changed = self.try_out(state, change).await?;
        self.prove(state, change, &changed).await
    }

    async fn prove(
        self,
        state: &AppState,
        change: &Change,
        changed: &Changed,
    ) -> Result<Option<Made>, Detailed> {
        let (session, caller) = (self.session()?, &self.caller);
        let presented = self.presented.as_ref();
        let presented = presented.ok_or_else(|| Detailed::confirm_needed(changed))?;
        let (signed_in, name) = (Some(session), Some(&session.name));
        let (address, headers) = (caller.address, &self.headers);
        let attempt = check(state, address, headers, signed_in, name, presented).await?;
        let caretaker = state.caretaker.as_ref();
        let saved = match &attempt.proof {
            Some(proof) => state.db.save(caller, change, proof, caretaker).await?,
            None => Saved::NotConfirmed,
        };
        match saved {
            Saved::Done(made) => {
                attempt.settle(true, Refusal::Confirm);
                state.mailer.look_soon();
                Ok(made)
            }
            Saved::NotConfirmed => {
                attempt.settle(false, Refusal::Confirm);
                Err(wrong_confirmation(state, session).await.into())
            }
            Saved::Refused(error) => {
                attempt.take_back();
                Err(error.into())
            }
        }
    }

    async fn try_out(&self, state: &AppState, change: &Change) -> Result<Changed, Detailed> {
        let trial = state.trials.one_more(self.session()?.id.to_hex());
        let _trial = trial.ok_or(ApiError::TOO_MANY_AT_ONCE)?;
        Ok(state.db.try_out(&self.caller, change).await?)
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

#[cfg(test)]
mod tests {
    use axum::http::header::COOKIE;

    use super::*;
    use crate::{
        api::tests::state,
        db::{NewAuthenticator, NewSession, SetUp},
        types::{AccountId, CookieSecret, SecretHash},
    };

    #[tokio::test]
    async fn at_most_64_sign_ins_from_new_browsers_wait() {
        let (_dir, state) = state().await;
        let passwords = &state.checks().unwrap().passwords;
        let address = IpAddr::from([192, 0, 2, 1]);
        let name = AccountName::parse("alice").unwrap();
        let browser = CookieSecret::generate();
        let password_hash = passwords.hash(&Password::presented("right")).await;
        let account = SetUp {
            id: &AccountId::generate(),
            name: &name,
            password_hash: &password_hash.unwrap(),
            authenticator: NewAuthenticator {
                sealed_totp: b"sealed",
                step: 0,
                recovery_codes: &[],
            },
        };
        let session = NewSession {
            id: &SecretHash::of("session"),
            browser: &SecretHash::of(browser.expose()),
            replaces: None,
        };
        let code = SecretHash::of("code");
        state.db.set_first_setup_code(&code).await.unwrap();
        let set_up = state.db.set_up_account(&code, &account, &session, address);
        set_up.await.unwrap();

        let presented = Credentials {
            password: "wrong".into(),
            totp: Some("000000".into()),
            recovery_code: None,
        };
        let sign_in = async |headers: &HeaderMap| {
            let checked = check(&state, address, headers, None, Some(&name), &presented).await;
            checked.map(|checked| checked.proof.is_some())
        };
        let new = HeaderMap::new();
        let mut known = HeaderMap::new();
        let cookie = format!("{}={}", cookie::BROWSER, browser.expose());
        known.insert(COOKIE, cookie.parse().unwrap());

        let waiting = (0..64).map(|_| passwords.turn(Place::Stranger).unwrap());
        let waiting: Vec<_> = waiting.collect();
        // More often than anybody can guess wrong in a row.
        for _ in 0..10 {
            assert_eq!(sign_in(&new).await, Err(ApiError::TOO_MANY_SIGN_INS));
        }
        assert_eq!(sign_in(&known).await, Ok(false));
        // None of these was a try.
        drop(waiting);
        for _ in 0..3 {
            assert_eq!(sign_in(&new).await, Ok(false));
        }
    }
}
