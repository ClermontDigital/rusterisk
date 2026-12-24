//! What every request passes first, whatever it wants.

use std::{
    fmt,
    net::IpAddr,
    str::FromStr,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use axum::{
    extract::{MatchedPath, Request, State},
    http::{
        HeaderValue, Method, StatusCode, Version,
        header::{CONNECTION, HOST},
    },
    middleware::Next,
    response::{IntoResponse, Response},
};
use rustls::pki_types::ServerName;
use thiserror::Error;
use tracing::info;

use super::{
    AppState,
    error::{ApiError, Code},
};

/// Whose request it is, as far as the connection says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Client {
    /// Good for limits, for the record and to show it. It proves nobody.
    pub address: IpAddr,
    /// It is the health check, which gets nothing else.
    pub is_own: bool,
}

/// What turns out about a request on its way, for the log. It is kept here because an answer can
/// take too long, and then there is none that could say it.
#[derive(Clone, Default)]
pub struct Noted(Arc<Found>);

#[derive(Default)]
struct Found {
    route: OnceLock<MatchedPath>,
    is_signed: AtomicBool,
}

impl Noted {
    pub fn route(&self, route: MatchedPath) {
        let _ = self.0.route.set(route);
    }

    /// It came with a session or a token that works.
    pub fn is_signed(&self) {
        self.0.is_signed.store(true, Ordering::Relaxed);
    }
}

/// Refuses what is not for this site, before anything else looks at it. Every request gets its line
/// in the log here, as long as strangers have not used up theirs.
pub async fn pass(State(state): State<AppState>, mut request: Request, next: Next) -> Response {
    let started = Instant::now();
    let method = request.method().clone();
    let client = request.extensions().get::<Client>().copied();
    let Some(client) = client else {
        return ApiError::INTERNAL.into_response();
    };
    let noted = Noted::default();
    request.extensions_mut().insert(noted.clone());
    let response = match refusal(&state.host, client, &request) {
        // Whoever sends such a thing has nothing more to say.
        Some(refusal) => ([(CONNECTION, "close")], refusal).into_response(),
        None => next.run(request).await,
    };
    log(&state, &method, client, &noted.0, started, &response);
    response
}

fn log(
    state: &AppState,
    method: &Method,
    client: Client,
    found: &Found,
    started: Instant,
    response: &Response,
) {
    // The route as written, because the real path may hold what someone typed by mistake.
    let route = found.route.get().map_or("", MatchedPath::as_str);
    if route == "/healthz" {
        return;
    }
    // Without a session, anyone can send as many as they like, and the log must not grow with them.
    let line = if found.is_signed.load(Ordering::Relaxed) {
        Some(None)
    } else {
        state.strangers_logged.line(Instant::now())
    };
    if let Some(left_out) = line {
        // A client can write any word there, of any length.
        let method = method.as_str();
        let method = method.get(..7).unwrap_or(method);
        let status = response.status().as_u16();
        let ms = started.elapsed().as_millis();
        let address = client.address;
        let code = response.extensions().get::<Code>().map(|code| code.0);
        info!(%method, route, status, ms, %address, code, left_out, "request");
    }
}

fn refusal(host: &OwnHost, client: Client, request: &Request) -> Option<ApiError> {
    let uri = request.uri();
    // The other forms are for proxies that pass on whatever anybody wants.
    let is_plain = request.version() == Version::HTTP_11
        && request.method() != Method::CONNECT
        && uri.authority().is_none()
        && uri.path().starts_with('/');
    let mut hosts = request.headers().get_all(HOST).iter();
    let (true, Some(asked), None) = (is_plain, hosts.next(), hosts.next()) else {
        return Some(ApiError::from_status(StatusCode::BAD_REQUEST));
    };
    if !host.is(asked) {
        return Some(ApiError::OTHER_HOST);
    }
    if client.is_own && (request.method(), uri.path()) != (&Method::GET, "/healthz") {
        return Some(ApiError::NO_RULE);
    }
    None
}

/// The `Host` that a request for this site has.
#[derive(Debug, Clone)]
pub struct OwnHost {
    pub name: Option<SiteName>,
    /// In development, the pages can come through a port of their own.
    pub any_port: bool,
}

impl OwnHost {
    fn is(&self, asked: &HeaderValue) -> bool {
        let (Some(name), Ok(asked)) = (&self.name, asked.to_str()) else {
            return false;
        };
        let (asked, port) = asked.split_once(':').unwrap_or((asked, "443"));
        asked.eq_ignore_ascii_case(&name.0) && (port == "443" || self.any_port)
    }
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
    use axum::body::Body;

    use super::*;

    const FRONT: Client = Client {
        address: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        is_own: false,
    };

    fn status(host: &OwnHost, request: axum::http::request::Builder) -> u16 {
        let request = request.body(Body::empty()).unwrap();
        let refusal = refusal(host, FRONT, &request);
        refusal.map_or(200, |refusal| refusal.into_response().status().as_u16())
    }

    fn own_host(name: &str, any_port: bool) -> OwnHost {
        let name = name.parse().ok();
        OwnHost { name, any_port }
    }

    #[test]
    fn hosts() {
        let site = own_host("pbx.example", false);
        let asked = |host: &OwnHost, value: &str| {
            let request = Request::builder().uri("/").header(HOST, value);
            status(host, request)
        };
        for own in [
            "pbx.example",
            "PBX.example",
            "pbx.example:443",
            "Pbx.Example:443",
        ] {
            assert_eq!(asked(&site, own), 200, "{own}");
        }
        for other in [
            "",
            "pbx.example:80",
            "pbx.example:8443",
            "pbx.example:",
            "pbx.example:443:443",
            "pbx.example.",
            "pbx.example.evil.example",
            "evil.example",
            "evil.example:443",
            "www.pbx.example",
            "192.0.2.1",
            "pbx.example, evil.example",
            "pbx.example evil.example",
            "user@pbx.example",
            "https://pbx.example",
        ] {
            assert_eq!(asked(&site, other), 421, "{other}");
        }
        // In development, only the port may differ.
        let development = own_host("localhost", true);
        for own in ["localhost", "localhost:5173", "localhost:8080"] {
            assert_eq!(asked(&development, own), 200, "{own}");
        }
        assert_eq!(asked(&development, "evil.example:8080"), 421);
        // Nobody can guess the name of a site that has none.
        for host in ["", "localhost", "pbx.example"] {
            assert_eq!(asked(&own_host("", false), host), 421, "{host}");
        }
    }

    #[test]
    fn only_plain_requests_with_one_host() {
        let site = own_host("pbx.example", false);
        let ask = |method: &str, uri: &str| {
            let request = Request::builder().method(method).uri(uri);
            request.header(HOST, "pbx.example")
        };
        assert_eq!(status(&site, ask("GET", "/")), 200);
        assert_eq!(status(&site, ask("OPTIONS", "/healthz?a=b")), 200);
        for (method, uri) in [
            ("GET", "https://pbx.example/"),
            ("GET", "http://evil.example/healthz"),
            ("CONNECT", "pbx.example:443"),
            ("CONNECT", "/"),
            ("GET", "pbx.example"),
            ("OPTIONS", "*"),
        ] {
            assert_eq!(status(&site, ask(method, uri)), 400, "{method} {uri}");
        }
        let twice = ask("GET", "/").header(HOST, "pbx.example");
        assert_eq!(status(&site, twice), 400);
        assert_eq!(status(&site, Request::builder().uri("/")), 400);
        for version in [Version::HTTP_09, Version::HTTP_10, Version::HTTP_2] {
            let request = ask("GET", "/").version(version);
            assert_eq!(status(&site, request), 400, "{version:?}");
        }
    }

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
