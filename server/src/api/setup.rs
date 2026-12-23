//! Making an account with a setup code, and adding an authenticator.

use std::time::{Instant, SystemTime};

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
};
use serde::{Deserialize, Serialize};

use super::{
    AppState, Body, Service,
    credentials::{Confirmed, Nothing},
    error::ApiError,
    session::NewCookies,
    to_the_end,
};
use crate::{
    db::{Caller, DbError, NewAuthenticator, Refusal, Session, SetUp, SetupFor},
    signin::{
        enrolment::{Enrolled, NewAccount, Purpose, Refused},
        passwords::Place,
        throttle::Key,
        totp::TotpSecret,
    },
    types::{AccountId, AccountName, Password, RecoveryCode, SecretHash, SetupCode},
};

#[derive(Deserialize)]
pub struct Start {
    code: String,
    name: String,
    password: String,
}

/// What the person puts into their authenticator app.
#[derive(Serialize)]
pub struct Enrolment {
    enrolment: String,
    totp_secret: String,
    totp_url: String,
}

#[derive(Deserialize)]
pub struct Finish {
    enrolment: String,
    totp: String,
}

#[derive(Serialize)]
pub struct RecoveryCodes {
    recovery_codes: Vec<String>,
}

pub async fn start(
    State(state): State<AppState>,
    caller: Caller,
    Body(body): Body<Start>,
) -> Result<Json<Enrolment>, ApiError> {
    let keys = vec![Key::address(caller.address)];
    let attempt = state.sign_in.throttle.attempt(keys, Instant::now());
    let attempt = attempt.map_err(ApiError::too_many_attempts)?;
    let setup_code = SetupCode::hash(&body.code);
    // First, so that only someone with a code learns anything else.
    let Some(setup_for) = state.db.setup_code(&setup_code).await? else {
        state.record_refusal(Refusal::SetUp, caller.address);
        return Err(ApiError::INVALID_SETUP_CODE);
    };
    attempt.was_right();

    let name = AccountName::parse(&body.name)?;
    let id = match setup_for {
        SetupFor::Account(id, only) if only == name => id,
        SetupFor::Account(..) => return Err(ApiError::OTHER_ACCOUNT),
        SetupFor::NewAccount if state.db.account_exists(&name).await? => {
            return Err(ApiError::ACCOUNT_EXISTS);
        }
        SetupFor::NewAccount => AccountId::generate(),
    };
    let password = Password::choose(&body.password, &name)?;
    let passwords = &state.checks()?.passwords;
    let password_hash = passwords.hash(Place::Confirmation, &password).await?;
    let account = NewAccount {
        setup_code,
        id,
        name: name.clone(),
        password_hash,
    };
    Ok(Json(
        state.start_enrolment(Purpose::Account(account), &name),
    ))
}

pub async fn finish(
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    Body(body): Body<Finish>,
) -> Result<impl IntoResponse, ApiError> {
    let keys = vec![Key::address(caller.address)];
    let attempt = state.sign_in.throttle.attempt(keys, Instant::now());
    let attempt = attempt.map_err(ApiError::too_many_attempts)?;
    let is_setup = |purpose: &Purpose| matches!(purpose, Purpose::Account(_));
    let enrolled = state.finish_enrolment(&body, is_setup);
    // Wrong codes have a limit of their own. This one is for guessing enrolments.
    if !matches!(enrolled, Err(ApiError::ENROLMENT_ENDED)) {
        attempt.was_right();
    }
    let enrolled = enrolled?;
    // The enrolment is used up now, so the rest happens even if the caller hangs up.
    to_the_end(async move {
        let Purpose::Account(account) = &enrolled.purpose else {
            return Err(ApiError::ENROLMENT_ENDED);
        };
        let codes = NewRecoveryCodes::generate();
        let sealed_totp = state.checks()?.vault.seal(&account.id, &enrolled.secret);
        let cookies = NewCookies::generate(&state, &headers).await?;
        let set_up = SetUp {
            id: &account.id,
            name: &account.name,
            password_hash: &account.password_hash,
            authenticator: NewAuthenticator {
                sealed_totp: &sealed_totp,
                step: enrolled.step,
                recovery_codes: &codes.hashes,
            },
        };
        state
            .db
            .set_up_account(
                &account.setup_code,
                &set_up,
                &cookies.session(),
                caller.address,
            )
            .await
            .map_err(|error| match error {
                // Used, expired or cancelled since the first step.
                DbError::NotFound => ApiError::INVALID_SETUP_CODE,
                DbError::AlreadyExists => ApiError::ACCOUNT_EXISTS,
                other => other.into(),
            })?;
        state.sign_in.delete_first_secrets();
        Ok((StatusCode::CREATED, cookies.headers(), codes.shown()))
    })
    .await
}

/// The authenticator that the person has goes on working until the new one has proved itself.
pub async fn start_replacing(
    State(state): State<AppState>,
    session: Session,
    Confirmed(Nothing): Confirmed<Nothing>,
) -> Json<Enrolment> {
    let purpose = Purpose::Replace {
        account: session.account,
        session: session.id,
    };
    Json(state.start_enrolment(purpose, &session.name))
}

pub async fn finish_replacing(
    State(state): State<AppState>,
    caller: Caller,
    session: Session,
    Body(body): Body<Finish>,
) -> Result<Json<RecoveryCodes>, ApiError> {
    let is_mine = |purpose: &Purpose| match purpose {
        Purpose::Replace { session: only, .. } => only.matches(&session.id),
        Purpose::Account(_) => false,
    };
    let enrolled = state.finish_enrolment(&body, is_mine)?;
    to_the_end(async move {
        let codes = NewRecoveryCodes::generate();
        let vault = &state.checks()?.vault;
        let authenticator = NewAuthenticator {
            sealed_totp: &vault.seal(&session.account, &enrolled.secret),
            step: enrolled.step,
            recovery_codes: &codes.hashes,
        };
        state
            .db
            .replace_authenticator(&caller, &session, &authenticator)
            .await?;
        Ok(codes.shown())
    })
    .await
}

impl Service {
    fn start_enrolment(&self, purpose: Purpose, name: &AccountName) -> Enrolment {
        let secret = TotpSecret::generate();
        let (totp_secret, totp_url) = (secret.base32(), secret.url(name));
        let enrolments = &self.sign_in.enrolments;
        let id = enrolments.start(purpose, secret, Instant::now());
        Enrolment {
            enrolment: id.expose().to_owned(),
            totp_secret,
            totp_url,
        }
    }

    fn finish_enrolment(
        &self,
        body: &Finish,
        is_mine: impl Fn(&Purpose) -> bool,
    ) -> Result<Enrolled, ApiError> {
        let (now, clock) = (Instant::now(), SystemTime::now());
        let enrolments = &self.sign_in.enrolments;
        enrolments
            .finish(&body.enrolment, &body.totp, is_mine, now, clock)
            .map_err(|refused| match refused {
                Refused::WrongCode => ApiError::WRONG_CODE,
                Refused::Unknown | Refused::TooManyWrongCodes => ApiError::ENROLMENT_ENDED,
            })
    }
}

struct NewRecoveryCodes {
    codes: Vec<RecoveryCode>,
    hashes: Vec<SecretHash>,
}

impl NewRecoveryCodes {
    fn generate() -> Self {
        let codes: Vec<_> = (0..RecoveryCode::PER_ACCOUNT)
            .map(|_| RecoveryCode::generate())
            .collect();
        let hashes = codes.iter().map(|c| RecoveryCode::hash(c.expose()));
        Self {
            hashes: hashes.collect(),
            codes,
        }
    }

    fn shown(self) -> Json<RecoveryCodes> {
        let codes = self.codes.iter().map(|code| code.expose().to_owned());
        Json(RecoveryCodes {
            recovery_codes: codes.collect(),
        })
    }
}
