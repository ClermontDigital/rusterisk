//! The log, from the real program.

use std::{
    env,
    io::{BufRead, BufReader},
    net::SocketAddr,
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    thread,
};

use serde_json::{Value, json};
use tokio::net::TcpStream;

use crate::{
    people::{Authenticator, Browser, PASSWORD, SITE},
    support::{exchange, until},
};

/// The one that was built for the tests, or the one that `RUSTERISK_SHIPPED` names.
pub struct Program {
    child: Child,
    log: Arc<Mutex<String>>,
    addr: SocketAddr,
}

impl Drop for Program {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

impl Program {
    /// The call engine is in the same folder, if there is one. Returns once it listens.
    pub async fn start(dir: &Path, settings: &[(&str, &str)]) -> Self {
        let shipped = env::var_os("RUSTERISK_SHIPPED");
        let built = env!("CARGO_BIN_EXE_rusterisk-server").into();
        let mut child = Command::new(shipped.unwrap_or(built))
            .env_clear()
            .env("RUSTERISK_DATA_DIR", dir.join("data"))
            .env("RUSTERISK_ENGINE_SOCKET", dir.join("engine.sock"))
            .env("RUSTERISK_DEV_LISTEN", "127.0.0.1:0")
            .env("RUSTERISK_NAME", "test")
            .env("RUSTERISK_APPLY_WAIT_MS", "1")
            .envs(settings.iter().copied())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = child.stdout.take().unwrap();
        let log = Arc::new(Mutex::new(String::new()));
        let copy = log.clone();
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                copy.lock().unwrap().push_str(&(line + "\n"));
            }
        });
        let addr = SocketAddr::from(([127, 0, 0, 1], 0));
        let mut program = Self { child, log, addr };
        until(async || program.text().contains("listening")).await;
        let addr = program.text().lines().find_map(|line| {
            let (_, addr) = line.split_once("listening addr=")?;
            addr.trim().parse().ok()
        });
        program.addr = addr.unwrap();
        program
    }

    pub async fn connect(&self) -> TcpStream {
        TcpStream::connect(self.addr).await.unwrap()
    }

    /// For the measurement in `weight.rs`.
    #[cfg(target_os = "linux")]
    pub fn id(&self) -> u32 {
        self.child.id()
    }

    fn text(&self) -> String {
        self.log.lock().unwrap().clone()
    }
}

/// Whoever made the mistake looks here, or at the web pages.
#[tokio::test]
async fn a_bad_setting_is_reported_and_stops_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let bad = [
        ("RUSTERISK_URL", "pbx.example"),
        ("RUSTERISK_WS_URL", "http://pbx.example/ws"),
    ];
    let program = Program::start(dir.path(), &bad).await;
    let token = std::fs::read_to_string(dir.path().join("data/admin-token")).unwrap();
    let call = async |method: &str, path: &str, headers: &str, body: Value| {
        let body = body.to_string();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: test\r\nConnection: close\r\n{headers}\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        exchange(program.connect().await, request.as_bytes()).await
    };
    let admin = format!("Authorization: Bearer {}\r\n", token.trim());
    let status = call("GET", "/api/v1/status", &admin, json!({})).await;
    let names = bad.map(|(name, _)| name);
    assert_eq!(status.json()["ignored_settings"], json!(names));
    for name in names {
        let lines = program.text();
        let mut lines = lines.lines().filter(|line| line.contains(name));
        let line = lines.next().unwrap();
        assert!(line.contains("ERROR"), "{line}");
        assert!(line.contains(&format!("{name}: must")), "{line}");
    }
    // Phones can be added and removed, but none can be paired without an address to give it.
    let new = json!({"number": "101", "name": "Reception"});
    let created = call("POST", "/api/v1/extensions", &admin, new).await;
    assert_eq!(created.status, 201);
    let pairing = "/api/v1/extensions/101/pairing";
    let refused = call("POST", pairing, &admin, json!({})).await;
    assert_eq!(refused.error(), "no_app_address");
    let deleted = call("DELETE", "/api/v1/extensions/101", &admin, json!({})).await;
    assert_eq!(deleted.status, 200);
}

/// Each of the two is valid, so nothing else would say why no browser gets an answer.
#[tokio::test]
async fn an_address_that_does_not_fit_the_name_is_reported() {
    for (url, is_reported) in [("https://pbx.example", true), ("https://test", false)] {
        let dir = tempfile::tempdir().unwrap();
        let program = Program::start(dir.path(), &[("RUSTERISK_URL", url)]).await;
        let text = program.text();
        let mut lines = text.lines();
        let line = lines.find(|line| line.contains("the address in RUSTERISK_URL"));
        assert_eq!(line.is_some(), is_reported, "{text}");
        assert!(line.is_none_or(|line| line.contains("ERROR")), "{text}");
    }
}

/// The two that change nothing about calls are no reason to stop either.
#[tokio::test]
async fn a_bad_log_level_or_waiting_time_is_reported_too() {
    let dir = tempfile::tempdir().unwrap();
    let bad = [
        ("RUSTERISK_APPLY_WAIT_MS", "soon"),
        ("RUSTERISK_LOG", "loud=very"),
    ];
    let program = Program::start(dir.path(), &bad).await;
    let token = std::fs::read_to_string(dir.path().join("data/admin-token")).unwrap();
    let request = format!(
        "GET /api/v1/status HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\
         Authorization: Bearer {}\r\n\r\n",
        token.trim()
    );
    let status = exchange(program.connect().await, request.as_bytes()).await;
    let names = bad.map(|(name, _)| name);
    assert_eq!(status.json()["ignored_settings"], json!(names));
    for name in names {
        let text = program.text();
        let line = text.lines().find(|line| line.contains(name)).unwrap();
        assert!(line.contains("ERROR"), "{line}");
        assert!(line.contains(&format!("{name}: must")), "{line}");
    }
}

/// With everything in the log that it can hold, a whole visit leaves no secret there.
#[tokio::test]
async fn secrets_are_never_logged() {
    let dir = tempfile::tempdir().unwrap();
    let settings = [("RUSTERISK_URL", SITE), ("RUSTERISK_LOG", "trace")];
    let program = Program::start(dir.path(), &settings).await;
    let text = || program.text();

    let code = std::fs::read_to_string(dir.path().join("data/setup-code")).unwrap();
    let mut secrets = vec![code.trim().to_owned(), PASSWORD.to_owned()];
    let mut browser = Browser::default();
    let mut call = async |method: &str, path: &str, body: Value| {
        let cookies: Vec<_> = browser
            .cookies
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        let body = body.to_string();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: test\r\nConnection: close\r\nOrigin: {SITE}\r\n\
             Content-Type: application/json\r\nCookie: {}\r\nContent-Length: {}\r\n\r\n{body}",
            cookies.join("; "),
            body.len()
        );
        let answer = exchange(program.connect().await, request.as_bytes()).await;
        browser.keep_cookies(&answer);
        assert!(answer.status < 300, "{answer:?}");
        let cookies = browser.cookies.values().cloned().collect::<Vec<_>>();
        (answer.body, cookies)
    };
    let start = json!({"code": code, "name": "alice", "password": PASSWORD});
    let (started, _) = call("POST", "/api/v1/setup/start", start).await;
    let started: Value = serde_json::from_str(&started).unwrap();
    for field in ["enrolment", "totp_secret"] {
        secrets.push(started[field].as_str().unwrap().to_owned());
    }
    let authenticator = Authenticator::from(&started);
    let finish = json!({"enrolment": started["enrolment"], "totp": authenticator.code()});
    let (finished, cookies) = call("POST", "/api/v1/setup/finish", finish).await;
    secrets.extend(cookies);
    let finished: Value = serde_json::from_str(&finished).unwrap();
    let codes = finished["recovery_codes"].as_array().unwrap();
    secrets.extend(codes.iter().map(|code| code.as_str().unwrap().to_owned()));
    let next = authenticator.next_code();
    let body = json!({"name": "alice", "password": PASSWORD, "totp": next});
    let (_, cookies) = call("POST", "/api/v1/session", body).await;
    secrets.extend(cookies);
    let recovery = codes[0].as_str().unwrap();
    let body = json!({"confirm": {"password": PASSWORD, "recovery_code": recovery}});
    let (offer, _) = call("POST", "/api/v1/accounts", body).await;
    let offer: Value = serde_json::from_str(&offer).unwrap();
    secrets.push(offer["setup_code"].as_str().unwrap().to_owned());

    until(async || text().matches("route=\"/api/v1/accounts\"").count() == 1).await;
    let text = text();
    assert!(text.contains("/api/v1/setup/finish"));
    assert!(secrets.len() >= 17);
    for secret in secrets {
        assert!(!text.contains(&secret), "{secret} is in the log");
    }
}
