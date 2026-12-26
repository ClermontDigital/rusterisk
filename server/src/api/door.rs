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
use crate::shut::Shut;

/// Whose request it is, as far as the connection says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Client {
    /// Good for limits, for the record and to show it. It proves nobody.
    pub address: IpAddr,
    /// It is a command of this program, which gets only what is made for it.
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

/// Answers nothing but `/healthz` and the commands of this program while an update is being tried,
/// or while the data waits.
pub async fn stay_shut(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let client = request.extensions().get::<Client>();
    let is_own = client.is_some_and(|client| client.is_own);
    let path = request.uri().path();
    let (is_health, is_page) = (path == "/healthz", !path.starts_with("/api/"));
    let shut = if is_own || is_health {
        None
    } else {
        state.gate.shut().await
    };
    let Some(shut) = shut else {
        return next.run(request).await;
    };
    let error = match shut {
        Shut::Trial(_) => ApiError::UPDATE_ON_TRIAL,
        Shut::Data(_) => ApiError::DATA_WAITS,
    };
    let text = state.gate.notice(shut);
    if is_page {
        error.as_page(&text)
    } else {
        error.saying(&text)
    }
}

fn log(
    state: &AppState,
    method: &Method,
    client: Client,
    found: &Found,
    started: Instant,
    response: &Response,
) {
    // It comes every half minute, for ever.
    if client.is_own && response.status().is_success() {
        return;
    }
    // The route as written, because the real path may hold what someone typed by mistake.
    let route = found.route.get().map_or("", MatchedPath::as_str);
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
    if client.is_own {
        // Whatever the name of the site is, and also if it has none.
        let is_for_it =
            request.method() == Method::GET && ["/healthz", "/calls"].contains(&uri.path());
        return (!is_for_it).then_some(ApiError::NO_RULE);
    }
    (!host.is(asked)).then_some(ApiError::OTHER_HOST)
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
    use std::{convert::Infallible, fs, net::Ipv4Addr, sync::Arc, time::Duration};

    use axum::{
        body::{Body, Bytes},
        http::{
            header::{CONTENT_LENGTH, CONTENT_TYPE, RETRY_AFTER},
            request::Builder,
        },
    };
    use http_body_util::{BodyExt, channel::Channel};
    use serde_json::Value;
    use tower::ServiceExt;
    use tracing::Level;

    use super::*;
    use crate::{
        api::{error::FIRST_WORDS, router, tests::state},
        shut::{Gate, Waits},
        test_log::capture,
    };

    const FRONT: Client = Client {
        address: IpAddr::V4(Ipv4Addr::LOCALHOST),
        is_own: false,
    };

    fn status(host: &OwnHost, request: Builder) -> u16 {
        status_for(FRONT, host, request)
    }

    fn status_for(client: Client, host: &OwnHost, request: Builder) -> u16 {
        let request = request.body(Body::empty()).unwrap();
        let refusal = refusal(host, client, &request);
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

    /// Otherwise a mistake in the settings would keep the server's own commands out as well.
    #[test]
    fn its_own_commands_need_no_name() {
        let own = Client {
            is_own: true,
            ..FRONT
        };
        for host in [own_host("pbx.example", false), own_host("", false)] {
            let ask = |path: &str| Request::builder().uri(path).header(HOST, "other");
            assert_eq!(status_for(own, &host, ask("/healthz")), 200);
            assert_eq!(status_for(own, &host, ask("/calls")), 200);
            assert_eq!(status_for(own, &host, ask("/calls").method("POST")), 403);
            assert_eq!(status_for(own, &host, ask("/")), 403);
            assert_eq!(status_for(FRONT, &host, ask("/healthz")), 421);
            // It speaks HTTP as everybody has to.
            assert_eq!(
                status_for(own, &host, Request::builder().uri("/healthz")),
                400
            );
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

    /// Whoever looks after the server has to find out which limit stopped whom.
    #[tokio::test]
    async fn the_log_says_who_came_and_which_limit_stopped_them() {
        let (logged, _guard) = capture(Level::INFO);
        let (_dir, state) = state().await;
        let router = router(state, Duration::from_millis(500));
        let ask = async |from: u8, request: Builder, body: Body| {
            let address = Ipv4Addr::new(192, 0, 2, from).into();
            let is_own = from >= 8;
            let request = request.extension(Client { address, is_own });
            let answer = router.clone().oneshot(request.body(body).unwrap());
            answer.await.unwrap().status().as_u16()
        };
        let request = |method: &str, path: &str| {
            let request = Request::builder().method(method).uri(path);
            request.header(HOST, "test")
        };
        let to_pair = || request("POST", "/api/v1/pair");

        let other = Request::builder().header(HOST, "other");
        assert_eq!(ask(1, other, Body::empty()).await, 421);
        let guess = r#"{"code":"x","device_name":"Phone","platform":"ios"}"#;
        for status in [403; 10].into_iter().chain([429]) {
            let request = to_pair().header(CONTENT_TYPE, "application/json");
            assert_eq!(ask(2, request, guess.into()).await, status);
        }
        let large = to_pair().header(CONTENT_LENGTH, 20_000);
        assert_eq!(ask(3, large, Body::empty()).await, 413);
        let (_waits, never) = Channel::<Bytes, Infallible>::new(1);
        assert_eq!(ask(4, to_pair(), Body::new(never)).await, 503);
        let odd = request(&"M".repeat(500), "/api/v1/pair");
        assert_eq!(ask(5, odd, Body::empty()).await, 405);
        assert_eq!(
            ask(6, request("GET", "/api/v1/session"), Body::empty()).await,
            200
        );
        for (from, path, status) in [
            (7, "/healthz", 200),
            (8, "/healthz", 200),
            (9, "/api/v1/session", 403),
        ] {
            let answer = ask(from, request("GET", path), Body::empty()).await;
            assert_eq!(answer, status, "{path}");
        }

        let line = |from: u8| {
            let address = format!(" address=192.0.2.{from}");
            let text = logged.text();
            let line = text.lines().rfind(|line| line.contains(&address));
            line.unwrap().to_owned()
        };
        for (from, wanted) in [
            (1, r#"method=GET route="" status=421 "#),
            (1, r#"code="bad_request""#),
            (2, r#"method=POST route="/api/v1/pair" status=429 "#),
            (2, r#"code="too_many_attempts""#),
            (3, r#"status=413 "#),
            (3, r#"code="too_large""#),
            (4, r#"route="/api/v1/pair" status=503 "#),
            (4, r#"code="too_slow""#),
            (5, r#"method=MMMMMMM route="#),
            (6, r#"route="/api/v1/session" status=200 "#),
            (7, r#"route="/healthz" status=200 "#),
            (9, r#"route="" status=403 "#),
        ] {
            assert!(line(from).contains(wanted), "{wanted}: {}", line(from));
        }
        assert!(!line(6).contains("code="), "{}", line(6));
        // The health check comes every half minute, for ever.
        assert!(!logged.text().contains("192.0.2.8"));
    }

    /// Whoever replaces the server has to see the calls while an update is being tried.
    #[tokio::test]
    async fn while_the_pages_are_shut_two_answers_are_left() {
        let (dir, mut state) = state().await;
        let trial = dir.path().join("trial/trial");
        let waiting = Gate::for_tests(dir.path(), Some(Waits::OtherMachine));
        for code in ["update_on_trial", "data_waits"] {
            if code == "data_waits" {
                Arc::get_mut(&mut state).unwrap().gate = waiting.clone();
            } else {
                fs::write(&trial, "").unwrap();
            }
            let router = router(state.clone(), Duration::from_secs(20));
            let ask_for = async |host: &str, is_own, method: &str, path: &str| {
                let request = Request::builder().method(method).uri(path);
                let request = request.header(HOST, host);
                let request = request.extension(Client { is_own, ..FRONT });
                let answer = router.clone().oneshot(request.body(Body::empty()).unwrap());
                answer.await.unwrap()
            };
            let ask = async |is_own, method: &str, path: &str| {
                ask_for("test", is_own, method, path).await
            };
            for (path, kind) in [
                ("/", "text/plain; charset=utf-8"),
                ("/voicemail", "text/plain; charset=utf-8"),
                ("/calls", "text/plain; charset=utf-8"),
                ("/api/v1/session", "application/json"),
                ("/api/v1/nothing", "application/json"),
            ] {
                let answer = ask(false, "GET", path).await;
                assert_eq!(answer.status(), 503, "{path}");
                assert_eq!(answer.headers()[RETRY_AFTER], "60");
                assert_eq!(answer.headers()[CONTENT_TYPE], kind, "{path}");
                let body = answer.into_body().collect().await.unwrap().to_bytes();
                let body = String::from_utf8(body.to_vec()).unwrap();
                assert!(body.contains("obody can change anything here"), "{body}");
                assert_eq!(body.contains(code), kind == "application/json", "{body}");
            }
            assert_eq!(ask(false, "POST", "/api/v1/pair").await.status(), 503);
            // Who does not know the name learns nothing.
            let stranger = ask_for("other.example", false, "GET", "/").await;
            assert_eq!(stranger.status(), 421);
            assert_eq!(ask(false, "GET", "/healthz").await.status(), 200);
            assert_eq!(ask(true, "GET", "/healthz").await.status(), 200);
            assert_eq!(ask(true, "GET", "/calls").await.status(), 200);
            assert_eq!(ask(true, "GET", "/api/v1/session").await.status(), 403);
            fs::remove_file(&trial).ok();
            // The first of the two ends without a new start.
            let is_open = ask(false, "GET", "/api/v1/session").await.status() == 200;
            assert_eq!(is_open, code == "update_on_trial");
        }
    }

    /// What somebody reads at the pages, which is what the API says as well.
    async fn said(state: &AppState) -> String {
        let router = router(state.clone(), Duration::from_secs(20));
        let get = async |path: &str| {
            let request = Request::builder().uri(path).header(HOST, "test");
            let request = request.extension(FRONT).body(Body::empty()).unwrap();
            let answer = router.clone().oneshot(request).await.unwrap();
            let body = answer.into_body().collect().await.unwrap().to_bytes();
            String::from_utf8(body.to_vec()).unwrap()
        };
        let answer: Value = serde_json::from_str(&get("/api/v1/session").await).unwrap();
        let text = answer["error"]["message"].as_str().unwrap();
        assert_eq!(get("/").await, format!("{FIRST_WORDS}\n\n{text}\n"));
        text.to_owned()
    }

    #[tokio::test]
    async fn the_shut_pages_say_whom_to_ask() {
        let (dir, mut state) = state().await;
        let mut wait = |waits| {
            Arc::get_mut(&mut state).unwrap().gate = Gate::for_tests(dir.path(), waits);
            state.clone()
        };
        let ask = "These pages are shut until somebody has done something on the server itself. \
                   Ask whoever runs the server. Its log says what. Until then nobody can change \
                   anything here";
        for waits in [Waits::NoMachine, Waits::OtherMachine, Waits::OlderCopy] {
            assert_eq!(
                said(&wait(Some(waits))).await,
                format!(
                    "{ask}, and nobody can call with the app or in a browser. This does not stop \
                     desk phones."
                )
            );
        }
        let state = wait(None);
        let trial = dir.path().join("trial");
        fs::write(trial.join("trial"), "").unwrap();
        let text = said(&state).await;
        assert!(
            text.starts_with("An update is being tried since "),
            "{text}"
        );
        let rest = "Nobody can change anything here until that is over. This does not stop phones \
                    or calls.";
        assert!(text.ends_with(rest), "{text}");
        fs::remove_dir_all(trial).unwrap();
        let text = said(&state).await;
        assert_eq!(text, format!("{ask}. This does not stop phones or calls."));
    }

    /// Whoever opens a page reads them first, whoever made it.
    #[test]
    fn the_first_words_are_those_of_the_pages() {
        let page = include_str!("../../../web/index.html");
        let (_, words) = page.split_once("<p class=\"inside\">").unwrap();
        let (words, _) = words.split_once("</p>").unwrap();
        let (_picture, words) = words.split_once("</svg>").unwrap();
        let words = words.replace("<strong>", "").replace("</strong>", "");
        let words: Vec<_> = words.split_whitespace().collect();
        assert_eq!(words.join(" "), FIRST_WORDS);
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
