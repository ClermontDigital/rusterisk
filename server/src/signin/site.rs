//! The address of the site, and which requests come from its own pages.

use std::{fmt, net::IpAddr, str::FromStr};

use axum::http::{
    HeaderMap, HeaderName, Uri,
    header::{CONTENT_TYPE, ORIGIN},
};
use thiserror::Error;

/// Where people open the web GUI, written the way browsers write it in `Origin`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteUrl(String);

#[derive(Debug, Error, PartialEq, Eq)]
pub enum InvalidSiteUrl {
    #[error("must be an address without a path, such as https://pbx.example")]
    NotAnAddress,
    #[error("must start with https://, except on this machine")]
    NotEncrypted,
}

impl SiteUrl {
    /// Whether a request that changes something comes from a page of this site. Other sites can
    /// send requests too, but cannot choose this header. `Host` says nothing about that: their
    /// requests have the right one as well.
    pub fn sent(&self, headers: &HeaderMap) -> bool {
        let is_json = single(headers, CONTENT_TYPE).is_some_and(|kind| {
            let kind = kind.split(';').next().unwrap_or_default();
            kind.trim().eq_ignore_ascii_case("application/json")
        });
        is_json && single(headers, ORIGIN) == Some(&self.0)
    }

    pub fn is_encrypted(&self) -> bool {
        self.0.starts_with("https://")
    }

    /// Without the port. An IPv6 address keeps its brackets.
    pub fn host(&self) -> &str {
        let (_, host) = self.0.split_once("://").unwrap_or_default();
        match host.find(']') {
            Some(end) => &host[..=end],
            None => host.split(':').next().unwrap_or_default(),
        }
    }

    /// Another one than usual.
    pub fn has_port(&self) -> bool {
        !self.0.ends_with(self.host())
    }
}

/// `None` as well when it is there twice, because then nobody can say which one counts.
fn single(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    let mut values = headers.get_all(name).iter();
    match (values.next(), values.next()) {
        (Some(value), None) => value.to_str().ok(),
        _ => None,
    }
}

impl fmt::Display for SiteUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for SiteUrl {
    type Err = InvalidSiteUrl;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        // The parser drops a fragment without a word.
        if text.contains(['#', '?', '@']) {
            return Err(InvalidSiteUrl::NotAnAddress);
        }
        let uri: Uri = text.parse().map_err(|_| InvalidSiteUrl::NotAnAddress)?;
        let (Some(scheme), Some(host)) = (uri.scheme_str(), uri.host()) else {
            return Err(InvalidSiteUrl::NotAnAddress);
        };
        let has_port = uri.authority().is_some_and(|a| a.as_str() != host);
        if host.is_empty() || uri.path() != "/" || (has_port && uri.port_u16().is_none()) {
            return Err(InvalidSiteUrl::NotAnAddress);
        }
        let host = host.to_ascii_lowercase();
        let ip = host.trim_start_matches('[').trim_end_matches(']').parse();
        let this_machine = host == "localhost" || ip.is_ok_and(|ip: IpAddr| ip.is_loopback());
        let usual_port = match scheme {
            "https" => 443,
            "http" if this_machine => 80,
            "http" => return Err(InvalidSiteUrl::NotEncrypted),
            _ => return Err(InvalidSiteUrl::NotAnAddress),
        };
        // Browsers leave the usual port out.
        let port = uri.port_u16().filter(|port| *port != usual_port);
        let port = port.map(|port| format!(":{port}")).unwrap_or_default();
        Ok(Self(format!("{scheme}://{host}{port}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_written_as_browsers_do() {
        for (given, kept) in [
            ("https://pbx.example", "https://pbx.example"),
            ("https://PBX.example/", "https://pbx.example"),
            ("https://pbx.example:443", "https://pbx.example"),
            ("https://pbx.example:8443/", "https://pbx.example:8443"),
            ("http://localhost:8080", "http://localhost:8080"),
            ("http://localhost:80", "http://localhost"),
            ("http://127.0.0.1:8080", "http://127.0.0.1:8080"),
            ("http://[::1]:8080", "http://[::1]:8080"),
        ] {
            assert_eq!(given.parse::<SiteUrl>().unwrap().to_string(), kept);
        }
    }

    #[test]
    fn hosts() {
        for (url, host, has_port) in [
            ("https://pbx.example", "pbx.example", false),
            ("https://pbx.example:443", "pbx.example", false),
            ("https://pbx.example:8443", "pbx.example", true),
            ("https://[2001:db8::1]", "[2001:db8::1]", false),
            ("https://[2001:db8::1]:8443", "[2001:db8::1]", true),
            ("https://192.0.2.1", "192.0.2.1", false),
        ] {
            let url: SiteUrl = url.parse().unwrap();
            assert_eq!((url.host(), url.has_port()), (host, has_port));
        }
    }

    #[test]
    fn other_addresses_are_refused() {
        for bad in [
            "pbx.example",
            "https://",
            "https://pbx.example/phones",
            "https://pbx.example/?a",
            "https://pbx.example/#a",
            "https://user@pbx.example",
            "https://pbx.example:99999",
            "https://pbx.example:",
            "ftp://pbx.example",
            "/",
            "*",
            "null",
        ] {
            let parsed = bad.parse::<SiteUrl>();
            assert_eq!(parsed, Err(InvalidSiteUrl::NotAnAddress), "{bad}");
        }
        for bad in [
            "http://pbx.example",
            "http://192.168.1.5:8080",
            "http://localhost.example",
            "http://127.0.0.1.example",
        ] {
            let parsed = bad.parse::<SiteUrl>();
            assert_eq!(parsed, Err(InvalidSiteUrl::NotEncrypted), "{bad}");
        }
    }

    fn sent(headers: &[(&str, &str)]) -> bool {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            let name: HeaderName = name.parse().unwrap();
            map.append(name, value.parse().unwrap());
        }
        let site: SiteUrl = "https://pbx.example".parse().unwrap();
        site.sent(&map)
    }

    #[test]
    fn only_its_own_pages_count() {
        let json = ("content-type", "application/json");
        let origin = ("origin", "https://pbx.example");
        assert!(sent(&[json, origin]));
        assert!(sent(&[
            ("content-type", "application/json; charset=utf-8"),
            origin
        ]));
        assert!(!sent(&[json]));
        assert!(!sent(&[origin]));
        assert!(!sent(&[json, ("host", "pbx.example")]));
        assert!(!sent(&[json, origin, origin]));
        for other in [
            "null",
            "http://pbx.example",
            "https://pbx.example:8443",
            "https://pbx.example.evil.example",
            "https://evil.example",
            "https://PBX.example",
            "",
        ] {
            let headers = [json, ("origin", other), ("host", "evil.example")];
            assert!(!sent(&headers), "{other}");
        }
        for kind in [
            "text/plain",
            "application/x-www-form-urlencoded",
            "text/plain; application/json",
        ] {
            assert!(!sent(&[("content-type", kind), origin]), "{kind}");
        }
    }
}
