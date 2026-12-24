//! What is known about a request before anybody looks at what it wants.

use std::{fmt, net::IpAddr, str::FromStr};

use axum::{
    extract::Request,
    http::Method,
    middleware::Next,
    response::{IntoResponse, Response},
};
use rustls::pki_types::ServerName;
use thiserror::Error;

use super::error::ApiError;

/// Whose request it is, as far as the connection says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Client {
    /// Good for limits, for the record and to show it. It proves nobody.
    pub address: IpAddr,
    /// It is the health check, which gets nothing else.
    pub is_own: bool,
}

pub async fn pass(request: Request, next: Next) -> Response {
    let client = request.extensions().get::<Client>();
    let is_own = client.is_some_and(|client| client.is_own);
    if is_own && (request.method(), request.uri().path()) != (&Method::GET, "/healthz") {
        return ApiError::NO_RULE.into_response();
    }
    next.run(request).await
}

/// The one name of the site, in small letters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteName(String);

#[derive(Debug, Error, PartialEq, Eq)]
#[error("must be a name such as pbx.example")]
pub struct InvalidSiteName;

impl FromStr for SiteName {
    type Err = InvalidSiteName;

    /// The same names as in the front, which has a certificate for it.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let name = text.to_ascii_lowercase();
        match ServerName::try_from(name.as_str()) {
            Ok(ServerName::DnsName(_)) if !name.ends_with('.') => Ok(Self(name)),
            _ => Err(InvalidSiteName),
        }
    }
}

impl fmt::Display for SiteName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for (given, kept) in [
            ("pbx.example", "pbx.example"),
            ("PBX.Example", "pbx.example"),
            ("localhost", "localhost"),
        ] {
            assert_eq!(given.parse::<SiteName>().unwrap().to_string(), kept);
        }
        for bad in [
            "",
            "pbx.example.",
            "pbx.example:443",
            "https://pbx.example",
            "192.0.2.1",
            "[2001:db8::1]",
            "2001:db8::1",
            "pbx example",
            "pbx.example\r\nX: y",
            "*.example",
            "büro.example",
        ] {
            assert_eq!(bad.parse::<SiteName>(), Err(InvalidSiteName), "{bad}");
        }
    }
}
