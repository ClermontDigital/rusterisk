//! Errors as callers see them. What went wrong inside goes to the log and not into the answer.

use std::time::Duration;

use axum::{
    Json,
    http::{
        HeaderValue, StatusCode,
        header::{
            CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, REFERRER_POLICY, RETRY_AFTER,
            WWW_AUTHENTICATE, X_CONTENT_TYPE_OPTIONS,
        },
    },
    response::{IntoResponse, Response},
};
use serde::Serialize;
use tracing::error;

use crate::{db::DbError, types::Invalid};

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
    pub const METHOD_NOT_ALLOWED: Self = Self::new(
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
        "This address does not support that method.",
    );
    pub const UNAUTHORIZED: Self = Self::new(
        StatusCode::UNAUTHORIZED,
        "unauthorized",
        "This needs a valid token.",
    );
    pub const NO_RULE: Self =
        Self::new(StatusCode::FORBIDDEN, "forbidden", "Nobody may call this.");
    pub const INTERNAL: Self = Self::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
        "Something went wrong. The server's log has the details.",
    );
    pub const EXTENSION_EXISTS: Self = Self::new(
        StatusCode::CONFLICT,
        "extension_exists",
        "There already is an extension with this number.",
    );
    pub const TOO_MANY_DEVICES: Self = Self::new(
        StatusCode::CONFLICT,
        "too_many_devices",
        "This extension has as many devices as it can have. Remove one first.",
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

impl From<DbError> for ApiError {
    fn from(error: DbError) -> Self {
        match error {
            DbError::NotFound => Self::NOT_FOUND,
            DbError::TooManyDevices => Self::TOO_MANY_DEVICES,
            error => {
                error!(%error, "a request failed");
                Self::INTERNAL
            }
        }
    }
}

#[derive(Serialize)]
struct Body {
    error: Detail,
}

#[derive(Serialize)]
struct Detail {
    code: &'static str,
    message: &'static str,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Body {
            error: Detail {
                code: self.code,
                message: self.message,
            },
        };
        let mut response = (self.status, Json(body)).into_response();
        let headers = response.headers_mut();
        if self.status == StatusCode::UNAUTHORIZED {
            headers.insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        if let Some(wait) = self.retry_after {
            headers.insert(RETRY_AFTER, HeaderValue::from(wait.as_secs().max(1)));
        }
        response
    }
}

/// For every answer, whoever made it. None of them is a page: a browser that is led here must not
/// guess otherwise, show it inside another site, or keep a copy.
pub async fn protect(mut response: Response) -> Response {
    let headers = response.headers_mut();
    for (name, value) in [
        // Several answers hold secrets.
        (CACHE_CONTROL, "no-store"),
        (X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (REFERRER_POLICY, "no-referrer"),
        (
            CONTENT_SECURITY_POLICY,
            "default-src 'none'; frame-ancestors 'none'",
        ),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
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
