//! Signing in and out.

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header::SET_COOKIE},
    response::{AppendHeaders, IntoResponse},
};
use serde::{Deserialize, Serialize};

use super::{
    AppState, Body, cookie,
    credentials::{self, Credentials},
    error::ApiError,
};
use crate::{
    db::{Caller, DbError, NewSession, Refusal, Session},
    time::rfc3339,
    types::{AccountName, CookieSecret, SecretHash},
};

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SessionView {
    /// Nobody can sign in, and the server's log says why.
    Off,
    /// There is no account yet.
    Setup,
    SignedOut,
    SignedIn {
        account: AccountView,
        expires_at: String,
    },
}

#[derive(Serialize)]
pub struct AccountView {
    name: String,
}

/// Asking this does not keep a session going.
pub async fn show(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<SessionView>, ApiError> {
    let session = match cookie::read(&headers, cookie::SESSION) {
        Some(id) => state.db.session(&id, false).await?,
        None => None,
    };
    Ok(Json(match session {
        Some(session) => SessionView::SignedIn {
            account: AccountView {
                name: session.name.to_string(),
            },
            expires_at: rfc3339(session.expires_at),
        },
        None if state.sign_in.checks.is_none() => SessionView::Off,
        None if state.db.has_accounts().await? => SessionView::SignedOut,
        None => SessionView::Setup,
    }))
}

#[derive(Deserialize)]
pub struct SignIn {
    name: String,
    #[serde(flatten)]
    credentials: Credentials,
}

pub async fn sign_in(
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    Body(body): Body<SignIn>,
) -> Result<impl IntoResponse, ApiError> {
    // A name that breaks the rules belongs to nobody, and takes as long as any other.
    let name = AccountName::parse(&body.name).ok();
    let name = name.as_ref();
    let attempt = credentials::check(
        &state,
        caller.address,
        &headers,
        None,
        name,
        &body.credentials,
    )
    .await?;
    let cookies = NewCookies::generate(&state, &headers).await?;
    let was_right = match &attempt.proof {
        Some(proof) => {
            let session = cookies.session();
            state.db.sign_in(proof, &session, caller.address).await?
        }
        None => false,
    };
    attempt.settle(was_right, Refusal::SignIn);
    if was_right {
        Ok((StatusCode::NO_CONTENT, cookies.headers(), ()))
    } else {
        Err(ApiError::SIGN_IN_FAILED)
    }
}

pub async fn sign_out(
    State(state): State<AppState>,
    session: Session,
) -> Result<impl IntoResponse, ApiError> {
    state.db.end_session(&session.id).await?;
    let ended = AppendHeaders([(SET_COOKIE, cookie::end_session())]);
    Ok((StatusCode::NO_CONTENT, ended, ()))
}

type SetCookies = AppendHeaders<Vec<(HeaderName, HeaderValue)>>;

/// The cookies for a session that is about to start. The session always gets a new ID, so one that
/// someone else knows or planted is worth nothing.
pub struct NewCookies {
    session: CookieSecret,
    session_hash: SecretHash,
    /// Missing when the browser keeps the one it has.
    browser: Option<CookieSecret>,
    browser_hash: SecretHash,
    replaces: Option<SecretHash>,
}

impl NewCookies {
    pub async fn generate(state: &AppState, headers: &HeaderMap) -> Result<Self, DbError> {
        let session = CookieSecret::generate();
        // Kept only if this service gave it out. People can share a browser, so it may be known
        // for another account.
        let known = match cookie::read(headers, cookie::BROWSER) {
            Some(browser) if state.db.knows_browser_at_all(&browser).await? => Some(browser),
            _ => None,
        };
        let (browser, browser_hash) = match known {
            Some(hash) => (None, hash),
            None => {
                let secret = CookieSecret::generate();
                let hash = SecretHash::of(secret.expose());
                (Some(secret), hash)
            }
        };
        Ok(Self {
            session_hash: SecretHash::of(session.expose()),
            session,
            browser,
            browser_hash,
            replaces: cookie::read(headers, cookie::SESSION),
        })
    }

    pub fn session(&self) -> NewSession<'_> {
        NewSession {
            id: &self.session_hash,
            browser: &self.browser_hash,
            replaces: self.replaces.as_ref(),
        }
    }

    pub fn headers(&self) -> SetCookies {
        let session = Some(cookie::session(&self.session));
        let browser = self.browser.as_ref().map(cookie::browser);
        let cookies = session.into_iter().chain(browser);
        AppendHeaders(cookies.map(|cookie| (SET_COOKIE, cookie)).collect())
    }
}
