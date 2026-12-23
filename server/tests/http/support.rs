use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};

use rusterisk_server::{
    ami::AmiTiming,
    apply::ApplyTiming,
    config::{Config, Timing},
    server::Server,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::{sleep, timeout},
};

use crate::fake_ami::FakeAmi;

/// Long enough for a busy machine. Nothing waits this long when it works.
pub const PATIENCE: Duration = Duration::from_secs(20);

pub struct TestServer {
    server: Option<Server>,
    pub asterisk: FakeAmi,
    pub config: Config,
    dir: TempDir,
}

impl TestServer {
    /// The service with an Asterisk that is up and connected.
    pub async fn start() -> Self {
        Self::with(|_| {}).await
    }

    pub async fn with(change: impl FnOnce(&mut Config)) -> Self {
        let mut test = Self::without_asterisk(change).await;
        test.asterisk.start();
        test.until_status("connected", false).await;
        test
    }

    pub async fn without_asterisk(change: impl FnOnce(&mut Config)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let asterisk = FakeAmi::stopped(dir.path().join("generated"));
        let mut config = Config {
            data_dir: dir.path().join("data"),
            generated_dir: dir.path().join("generated"),
            ami_addr: asterisk.addr.to_string(),
            listen: SocketAddr::from(([127, 0, 0, 1], 0)),
            ws_url: Some("wss://pbx.example/ws".into()),
            pair_attempts_per_minute: 1000,
            timing: Timing {
                ami: AmiTiming {
                    retry_first: Duration::from_millis(10),
                    retry_longest: Duration::from_millis(50),
                    ..AmiTiming::default()
                },
                apply: ApplyTiming {
                    wait: PATIENCE,
                    retry_first: Duration::from_millis(10),
                    retry_longest: Duration::from_millis(50),
                    ..ApplyTiming::default()
                },
                request: PATIENCE * 2,
                ..Timing::default()
            },
            ..Config::default()
        };
        change(&mut config);
        Self {
            server: Some(Server::start(config.clone()).await.unwrap()),
            asterisk,
            config,
            dir,
        }
    }

    pub async fn stop(&mut self) {
        let server = self.server.take().expect("a running server");
        timeout(PATIENCE, server.shutdown())
            .await
            .expect("shutdown finishes");
    }

    pub async fn start_again(&mut self) {
        self.server = Some(Server::start(self.config.clone()).await.unwrap());
    }

    pub fn addr(&self) -> SocketAddr {
        self.server.as_ref().expect("a running server").addr()
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    pub fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap()
    }

    pub fn admin_token(&self) -> String {
        self.read("data/admin-token").trim().to_owned()
    }

    /// Calls the API with a JSON body and, unless it is empty, a token.
    pub async fn call(&self, method: &str, path: &str, token: &str, body: Value) -> Response {
        let body = if body.is_null() {
            String::new()
        } else {
            body.to_string()
        };
        self.send(method, path, token, "application/json", &body)
            .await
    }

    pub async fn send(
        &self,
        method: &str,
        path: &str,
        token: &str,
        content_type: &str,
        body: &str,
    ) -> Response {
        let authorization = if token.is_empty() {
            String::new()
        } else {
            format!("Authorization: Bearer {token}\r\n")
        };
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: test\r\nConnection: close\r\n{authorization}\
             Content-Type: {content_type}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        exchange(self.addr(), request.as_bytes()).await
    }

    pub async fn admin(&self, method: &str, path: &str, body: Value) -> Response {
        self.call(method, path, &self.admin_token(), body).await
    }

    pub async fn create(&self, number: &str) -> Value {
        let body = json!({"number": number, "name": "Reception"});
        let response = self.admin("POST", "/api/v1/extensions", body).await;
        assert_eq!(response.status, 201, "{response:?}");
        response.json()
    }

    pub async fn pairing_code(&self, number: &str) -> String {
        let path = format!("/api/v1/extensions/{number}/pairing");
        let response = self.admin("POST", &path, Value::Null).await;
        assert_eq!(response.status, 201, "{response:?}");
        response.json()["code"].as_str().unwrap().to_owned()
    }

    pub async fn pair_with(&self, code: &str) -> Response {
        let body = json!({"code": code, "device_name": "Sam’s iPhone", "platform": "ios"});
        self.call("POST", "/api/v1/pair", "", body).await
    }

    /// Pairs a new phone and returns the whole answer.
    pub async fn pair(&self, number: &str) -> Value {
        let response = self.pair_with(&self.pairing_code(number).await).await;
        assert_eq!(response.status, 201, "{response:?}");
        response.json()
    }

    pub async fn until_status(&self, asterisk: &str, pending: bool) {
        until(async || {
            let status = self.admin("GET", "/api/v1/status", Value::Null).await;
            let status = status.json();
            assert_eq!(status["pending"].is_object(), status["pending_changes"]);
            status["asterisk"] == asterisk && status["pending_changes"] == pending
        })
        .await;
    }
}

pub async fn until(condition: impl AsyncFn() -> bool) {
    timeout(PATIENCE, async {
        while !condition().await {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("this becomes true");
}

/// The permission bits of a file or directory.
pub fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub head: String,
    pub body: String,
}

impl Response {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| panic!("not JSON: {self:?}"))
    }

    /// What a change is answered with when Asterisk has been told.
    pub fn applied(&self) -> bool {
        assert_eq!(self.status, 200, "{self:?}");
        let json = self.json();
        assert_eq!(json.as_object().unwrap().len(), 1);
        json["applied"].as_bool().unwrap()
    }

    /// The error code, after checking that the error has the promised shape and nothing more.
    pub fn error(&self) -> String {
        let json = self.json();
        let error = json["error"].as_object().expect("an error");
        assert_eq!(json.as_object().unwrap().len(), 1);
        assert_eq!(error.len(), 2);
        assert!(error["message"].as_str().is_some_and(|m| !m.is_empty()));
        error["code"].as_str().unwrap().to_owned()
    }
}

/// Sends bytes exactly as given, so that tests can send what no HTTP client would.
pub async fn exchange(addr: SocketAddr, request: &[u8]) -> Response {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(request).await.unwrap();
    let mut answer = Vec::new();
    // The server may close while there is still unread input, which is an error after the answer.
    let _ = stream.read_to_end(&mut answer).await;
    let answer = String::from_utf8(answer).unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").expect("a complete answer");
    Response {
        status: head[9..12].parse().unwrap(),
        head: head.to_ascii_lowercase(),
        body: body.to_owned(),
    }
}
