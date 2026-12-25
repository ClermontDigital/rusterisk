//! Errors as callers see them. What went wrong inside goes to the log and not into the answer.

use std::{
    fmt::Display,
    sync::LazyLock,
    time::{Duration, Instant},
};

use axum::{
    Json,
    http::{
        HeaderName, HeaderValue, StatusCode,
        header::{
            CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, REFERRER_POLICY, RETRY_AFTER,
            STRICT_TRANSPORT_SECURITY, WWW_AUTHENTICATE, X_CONTENT_TYPE_OPTIONS,
        },
    },
    response::{IntoResponse, Response},
};
use link::Broken;
use serde::Serialize;
use serde_json::{Map, Value, json};
use tracing::{error, warn};

use super::{LINES_FOR_STRANGERS, limit::LogLimit};
use crate::{
    db::{DbError, Taken, Use, User, Why},
    mail::MailTrouble,
    signin::passwords::HashError,
    types::Invalid,
};

/// Every page says this first, also one that is not from `web/`, where `index.html` has it.
pub const FIRST_WORDS: &str = "The office's desk phones cannot call emergency services. In an \
                               emergency, call from a mobile phone.";

/// Before a client asks again whether the pages are open.
const SHUT_FOR: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: &'static str,
    retry_after: Option<Duration>,
}

impl ApiError {
    pub const NOT_FOUND: Self = Self::new(
        StatusCode::NOT_FOUND,
        "not_found",
        "There is no such thing here.",
    );
    /// Nobody who opens the pages in a browser can cause this.
    pub const OTHER_HOST: Self = Self::new(
        StatusCode::MISDIRECTED_REQUEST,
        "bad_request",
        "This server only answers to the name in RUSTERISK_NAME.",
    );
    pub const CALL_NOT_FOUND: Self = Self::new(
        StatusCode::NOT_FOUND,
        "call_not_found",
        "There is no such call for this phone.",
    );
    pub const METHOD_NOT_ALLOWED: Self = Self::new(
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
        "This address does not support that method.",
    );
    pub const UNAUTHORIZED: Self = Self::new(
        StatusCode::UNAUTHORIZED,
        "unauthorized",
        "Sign in first. Until there is an account, scripts can use the token in /data/admin-token.",
    );
    /// Said whatever the token was. Scripts that used the right one have to learn why it stopped.
    pub const ADMIN_TOKEN_ENDED: Self = Self::new(
        StatusCode::UNAUTHORIZED,
        "admin_token_ended",
        "The admin token stopped working when the first account was made, and scripts cannot use \
         this service for now. Sign in on the web pages.",
    );
    pub const NO_RULE: Self =
        Self::new(StatusCode::FORBIDDEN, "forbidden", "Nobody may call this.");
    pub const INTERNAL: Self = Self::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
        "Something went wrong. The server's log has the details.",
    );
    pub const DATABASE_HELD: Self = Self {
        retry_after: Some(Duration::from_secs(60)),
        ..Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "database_held",
            "Nothing was changed, because another program holds the server's database, for example \
             to copy it. Try again in a minute. This does not stop phones or calls.",
        )
    };
    pub const EXTENSION_EXISTS: Self = Self::new(
        StatusCode::CONFLICT,
        "extension_exists",
        "There already is an extension with this number.",
    );
    /// Colleagues dial groups and extensions in the same way.
    pub const NUMBER_EXISTS: Self = Self::new(
        StatusCode::CONFLICT,
        "number_exists",
        "There already is a group with this number.",
    );
    pub const NAME_EXISTS: Self = Self::new(
        StatusCode::CONFLICT,
        "name_exists",
        "There already is a group with this name.",
    );
    pub const INVALID_MEMBER: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "invalid_member",
        "Each member of a group is the number of an extension.",
    );
    pub const INVALID_TARGET: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "invalid_target",
        "A call that nobody takes can go to an extension or to a group that exists, or it ends.",
    );
    pub const IN_USE: Self = Self::new(
        StatusCode::CONFLICT,
        "in_use",
        "Something else still needs this. Change that first.",
    );
    pub const TOO_MANY_DEVICES: Self = Self::new(
        StatusCode::CONFLICT,
        "too_many_devices",
        "This extension has as many devices as it can have. Remove one first.",
    );
    pub const SITE_FULL: Self = Self::new(
        StatusCode::CONFLICT,
        "site_full",
        "This site has as many extensions, phones or groups as it can have. Remove one first.",
    );
    pub const BREAKS_RULE: Self = Self::new(
        StatusCode::CONFLICT,
        "breaks_rule",
        "The call engine would refuse this, so nothing was changed. The server's log says why.",
    );
    pub const NO_APP_ADDRESS: Self = Self::new(
        StatusCode::CONFLICT,
        "no_app_address",
        "The server does not know which address the app should use. Set RUSTERISK_WS_URL.",
    );
    /// The same for a code that never existed, was used, or expired.
    pub const INVALID_CODE: Self = Self::new(
        StatusCode::FORBIDDEN,
        "invalid_code",
        "This pairing code is not valid. It works once, for a short time.",
    );

    pub const SIGN_IN_OFF: Self = Self::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "sign_in_off",
        "The server cannot check who you are, because something is wrong with its files or \
         settings. Its log says what. This does not stop phones or calls.",
    );
    /// The same whichever part was wrong, and whether or not there is such an account.
    pub const SIGN_IN_FAILED: Self = Self::new(
        StatusCode::FORBIDDEN,
        "sign_in_failed",
        "The name, the password or the code is wrong. Each code works once, so wait for the next \
         one before you try again.",
    );
    pub const CONFIRM_FAILED: Self = Self::new(
        StatusCode::FORBIDDEN,
        "confirm_failed",
        "The password or the code is wrong. Each code works once, so wait for the next one before \
         you try again.",
    );
    pub const INVALID_FIELDS: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "invalid_body",
        "The body is missing a field, has one that is not known here, or one of the wrong type.",
    );
    /// Nothing else is wrong with it.
    pub const CONFIRM_NEEDED: Self = Self::new(
        StatusCode::FORBIDDEN,
        "confirm_needed",
        "This needs your password and a code. Nothing was changed yet.",
    );
    pub const NEEDS_ACCOUNT: Self = Self::new(
        StatusCode::FORBIDDEN,
        "needs_account",
        "Only someone who is signed in with an account can do this.",
    );
    pub const WRONG_ORIGIN: Self = Self::new(
        StatusCode::FORBIDDEN,
        "wrong_origin",
        "This request does not come from the address of this site. Open Rusterisk at the address in \
         RUSTERISK_URL.",
    );
    /// The same for a code that never existed, was used, or expired.
    pub const INVALID_SETUP_CODE: Self = Self::new(
        StatusCode::FORBIDDEN,
        "invalid_setup_code",
        "This setup code is not valid. It works once.",
    );
    pub const OTHER_ACCOUNT: Self = Self::new(
        StatusCode::FORBIDDEN,
        "other_account",
        "This setup code only sets up the account it was made for. Enter the name of that account.",
    );
    pub const ACCOUNT_EXISTS: Self = Self::new(
        StatusCode::CONFLICT,
        "account_exists",
        "There already is an account with this name.",
    );
    pub const LAST_ACCOUNT: Self = Self::new(
        StatusCode::CONFLICT,
        "last_account",
        "This is the last account that can sign in, so it has to stay.",
    );
    pub const WRONG_CODE: Self = Self::new(
        StatusCode::FORBIDDEN,
        "wrong_code",
        "This is not the code that the authenticator shows now. If it is, check that the clocks of \
         the phone and of the server are right.",
    );
    pub const ENROLMENT_ENDED: Self = Self::new(
        StatusCode::FORBIDDEN,
        "enrolment_ended",
        "This took too long, or too many codes were wrong. Start again.",
    );
    pub const NOT_ALLOWED: Self = Self::new(
        StatusCode::FORBIDDEN,
        "not_allowed",
        "Administrators cannot play the messages of others here. Whoever runs the server decides \
         that, with RUSTERISK_ADMINS_PLAY_VOICEMAIL.",
    );
    /// The same for a message of someone else.
    pub const MESSAGE_NOT_FOUND: Self = Self::new(
        StatusCode::NOT_FOUND,
        "message_not_found",
        "This message is not there any more.",
    );
    pub const RECORDING_UNAVAILABLE: Self = Self {
        retry_after: Some(Duration::from_secs(60)),
        ..Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "recording_unavailable",
            "The recording cannot be read right now. Try again in a minute.",
        )
    };
    pub const NO_SUCH_PART: Self = Self::new(
        StatusCode::RANGE_NOT_SATISFIABLE,
        "no_such_part",
        "The recording is shorter than that.",
    );
    pub const INVALID_LINK: Self = Self::new(
        StatusCode::FORBIDDEN,
        "invalid_link",
        "This link does not work, or no longer does.",
    );
    pub const LINK_EXPIRED: Self = Self::new(
        StatusCode::FORBIDDEN,
        "link_expired",
        "This link has expired.",
    );
    pub const NO_MAIL_ADDRESS: Self = Self::new(
        StatusCode::CONFLICT,
        "no_mail_address",
        "There is no address to send this to.",
    );
    pub const MAIL_NOT_CONFIGURED: Self = Self::new(
        StatusCode::CONFLICT,
        "mail_not_configured",
        "This server cannot send mail. Its settings for that are missing or wrong.",
    );
    pub const MAIL_FAILED: Self = Self::new(
        StatusCode::BAD_GATEWAY,
        "mail_failed",
        "The mail server did not take the mail. The server's log says more.",
    );
    pub const UPDATE_ON_TRIAL: Self = Self {
        retry_after: Some(SHUT_FOR),
        ..Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "update_on_trial",
            "An update is being tried.",
        )
    };
    pub const DATA_WAITS: Self = Self {
        retry_after: Some(SHUT_FOR),
        ..Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "data_waits",
            "These pages are shut.",
        )
    };
    /// Whoever is told this has not used up a try.
    pub const TOO_MANY_SIGN_INS: Self = Self {
        retry_after: Some(Duration::from_secs(5)),
        ..Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_sign_ins",
            "Too many people are signing in at the same time. Try again in a few seconds.",
        )
    };
    pub const TOO_MANY_AT_ONCE: Self = Self {
        retry_after: Some(Duration::from_secs(1)),
        ..Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_requests",
            "There are too many requests from this address at the same time. Try again in a moment.",
        )
    };

    pub const fn new(status: StatusCode, code: &'static str, message: &'static str) -> Self {
        Self {
            status,
            code,
            message,
            retry_after: None,
        }
    }

    pub fn too_many_attempts(wait: Duration) -> Self {
        Self {
            retry_after: Some(wait),
            ..Self::from_status(StatusCode::TOO_MANY_REQUESTS)
        }
    }

    /// The same with these words.
    pub fn saying(self, message: &str) -> Response {
        self.answer(message, &Map::new())
    }

    fn answer(self, message: &str, details: &Map<String, Value>) -> Response {
        let body = Body {
            error: Detail {
                code: self.code,
                message,
                details,
            },
        };
        let mut response = (self.status, Json(body)).into_response();
        response.extensions_mut().insert(Code(self.code));
        let headers = response.headers_mut();
        if self.status == StatusCode::UNAUTHORIZED {
            headers.insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        if let Some(wait) = self.retry_after {
            headers.insert(RETRY_AFTER, HeaderValue::from(wait.as_secs().max(1)));
        }
        response
    }

    /// Only words, for a person who has opened a page.
    pub fn as_page(self, message: &str) -> Response {
        let mut response = self.saying(message);
        let plain = HeaderValue::from_static("text/plain; charset=utf-8");
        response.headers_mut().insert(CONTENT_TYPE, plain);
        *response.body_mut() = format!("{FIRST_WORDS}\n\n{message}\n").into();
        response
    }

    /// For refusals that come from the HTTP library and have no text we would want to show.
    pub fn from_status(status: StatusCode) -> Self {
        let (code, message) = match status {
            StatusCode::PAYLOAD_TOO_LARGE => ("too_large", "The request is too large."),
            StatusCode::UNSUPPORTED_MEDIA_TYPE => (
                "not_json",
                "The body must be JSON, with the content type application/json.",
            ),
            StatusCode::TOO_MANY_REQUESTS => (
                "too_many_attempts",
                "Too many attempts. Wait a minute and try again.",
            ),
            StatusCode::SERVICE_UNAVAILABLE => ("too_slow", "The request took too long."),
            status if status.is_client_error() => ("bad_request", "The request is not valid."),
            _ => return Self::INTERNAL,
        };
        Self::new(status, code, message)
    }
}

impl From<Invalid> for ApiError {
    fn from(invalid: Invalid) -> Self {
        Self::new(StatusCode::BAD_REQUEST, invalid.code, invalid.message)
    }
}

impl From<HashError> for ApiError {
    fn from(error: HashError) -> Self {
        failed(&error)
    }
}

/// Anyone can cause this while something is wrong with the database.
fn failed(error: &dyn Display) -> ApiError {
    static LOGGED: LazyLock<LogLimit> = LazyLock::new(|| LogLimit::new(LINES_FOR_STRANGERS));
    if let Some(left_out) = LOGGED.line(Instant::now()) {
        error!(%error, left_out, "a request failed");
    }
    ApiError::INTERNAL
}

impl From<DbError> for ApiError {
    fn from(error: DbError) -> Self {
        match error {
            DbError::NotFound => Self::NOT_FOUND,
            DbError::TooManyDevices => Self::TOO_MANY_DEVICES,
            DbError::Taken(Taken::Name) => Self::NAME_EXISTS,
            DbError::Taken(Taken::ByGroup) => Self::NUMBER_EXISTS,
            DbError::Taken(Taken::ByExtension) => Self::EXTENSION_EXISTS,
            DbError::NoSuchMember(_) => Self::INVALID_MEMBER,
            DbError::NoSuchTarget => Self::INVALID_TARGET,
            DbError::InUse(_) => Self::IN_USE,
            DbError::LastAccount => Self::LAST_ACCOUNT,
            DbError::NotLetIn => Self::UNAUTHORIZED,
            DbError::InvalidLink => Self::INVALID_LINK,
            DbError::LinkExpired => Self::LINK_EXPIRED,
            // The limits are the only rules for the site as a whole that a change can break.
            DbError::BreaksRule(broken) if &*broken.row == "site" => Self::SITE_FULL,
            DbError::BreaksRule(Broken { row, rule }) => {
                warn!(%row, %rule, "a change was refused, because it would break a rule");
                Self::BREAKS_RULE
            }
            DbError::Held => {
                failed(&error);
                Self::DATABASE_HELD
            }
            error => failed(&error),
        }
    }
}

impl From<MailTrouble> for ApiError {
    fn from(trouble: MailTrouble) -> Self {
        match trouble {
            MailTrouble::Db(error) => error.into(),
            MailTrouble::NoAddress => Self::NO_MAIL_ADDRESS,
            MailTrouble::NotConfigured => Self::MAIL_NOT_CONFIGURED,
            MailTrouble::Failed => Self::MAIL_FAILED,
            MailTrouble::TooMany(wait) => Self {
                message: "Too many mails were asked for. Wait before you try again.",
                ..Self::too_many_attempts(wait)
            },
        }
    }
}

/// Goes with the answer, so that the log can name the limit or the rule.
#[derive(Clone, Copy)]
pub struct Code(pub &'static str);

#[derive(Serialize)]
struct Body<'a> {
    error: Detail<'a>,
}

#[derive(Serialize)]
struct Detail<'a> {
    code: &'static str,
    message: &'a str,
    #[serde(flatten)]
    details: &'a Map<String, Value>,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        self.saying(self.message)
    }
}

/// An error that says what it is about. Nothing in it comes from the request.
#[derive(Debug)]
pub struct Detailed {
    error: ApiError,
    details: Map<String, Value>,
}

impl Detailed {
    /// What is wrong with this field, as the body calls it.
    pub fn field(field: &'static str, invalid: Invalid) -> Self {
        Self::from(ApiError::from(invalid)).with("field", field)
    }

    /// There is no extension with the number at this place, counted from 0.
    pub fn no_such_member(at: u32) -> Self {
        let error = Self::from(ApiError::INVALID_MEMBER);
        error.with("field", "members").with("at", at)
    }

    pub fn no_such_target() -> Self {
        Self::from(ApiError::INVALID_TARGET).with("field", "next")
    }

    fn with(mut self, name: &'static str, value: impl Into<Value>) -> Self {
        self.details.insert(name.into(), value.into());
        self
    }
}

impl From<ApiError> for Detailed {
    fn from(error: ApiError) -> Self {
        Self {
            error,
            details: Map::new(),
        }
    }
}

impl From<DbError> for Detailed {
    fn from(error: DbError) -> Self {
        match error {
            DbError::BreaksRule(Broken { row, rule }) => Self::from(ApiError {
                message: "The call engine would refuse this, so nothing was changed.",
                ..ApiError::BREAKS_RULE
            })
            .with("row", &*row)
            .with("rule", &*rule),
            DbError::Taken(taken) => {
                let field = match taken {
                    Taken::Name => "name",
                    Taken::ByGroup | Taken::ByExtension => "number",
                };
                Self::from(ApiError::from(DbError::Taken(taken))).with("field", field)
            }
            DbError::NoSuchMember(at) => Self::no_such_member(at),
            DbError::NoSuchTarget => Self::no_such_target(),
            DbError::InUse(uses) => {
                let by: Vec<_> = uses.by.iter().map(in_use_by).collect();
                Self::from(ApiError::IN_USE)
                    .with("used_by", by)
                    .with("more", uses.more)
            }
            error => ApiError::from(error).into(),
        }
    }
}

fn in_use_by(used: &Use) -> Value {
    let (kind, id) = match &used.user {
        User::Extension(number) => ("extension", json!(number)),
        User::Group(id) => ("group", json!(id)),
    };
    let why = match used.why {
        Why::Member => "member",
        Why::Then => "next",
    };
    json!({ "kind": kind, "id": id, "name": used.name, "why": why })
}

impl IntoResponse for Detailed {
    fn into_response(self) -> Response {
        self.error.answer(self.error.message, &self.details)
    }
}

/// For every answer, whoever made it. Unless the answer says otherwise, it is not a page: a browser
/// that is led here must not guess otherwise, show it inside another site, or keep a copy.
pub fn protect(mut response: Response, only_https: bool) -> Response {
    let headers = response.headers_mut();
    if only_https {
        // A year. Without it, someone in between can answer the first request, which has no
        // encryption when a person types only the name of the site.
        let value = HeaderValue::from_static("max-age=31536000");
        headers.insert(STRICT_TRANSPORT_SECURITY, value);
    }
    for (name, value) in [
        // Several answers hold secrets.
        (CACHE_CONTROL, "no-store"),
        (X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (REFERRER_POLICY, "no-referrer"),
        // For search engines. They have to be let in to see it, so there must be no robots.txt that
        // keeps them out.
        (HeaderName::from_static("x-robots-tag"), "noindex"),
        // A page that opened this one in a window of its own cannot reach into it.
        (
            HeaderName::from_static("cross-origin-opener-policy"),
            "same-origin",
        ),
        (
            CONTENT_SECURITY_POLICY,
            "default-src 'none'; frame-ancestors 'none'",
        ),
    ] {
        headers
            .entry(name)
            .or_insert(HeaderValue::from_static(value));
    }
    response
}

/// Gives every refusal the same shape, including those the HTTP library makes itself.
pub async fn shape_errors(response: Response) -> Response {
    let status = response.status();
    let is_error = status.is_client_error() || status.is_server_error();
    let is_ours = response
        .headers()
        .get(CONTENT_TYPE)
        .is_some_and(|kind| kind == "application/json");
    if is_error && !is_ours {
        ApiError::from_status(status).into_response()
    } else {
        response
    }
}
