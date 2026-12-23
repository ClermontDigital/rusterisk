use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use rusterisk_server::{
    ami::AmiTiming,
    apply::ApplyTiming,
    config::{Config, Timing},
    server::Server,
    time::rfc3339,
    voicemail::{VoicemailRules, VoicemailTiming},
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::{sleep, timeout},
};

use crate::{fake_ami::FakeAmi, sample::Sample};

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
        fs::create_dir_all(dir.path().join("voicemail/boxes")).unwrap();
        let asterisk = FakeAmi::stopped(dir.path().join("generated"));
        let mut config = Config {
            data_dir: dir.path().join("data"),
            generated_dir: dir.path().join("generated"),
            ami_addr: asterisk.addr.to_string(),
            listen: SocketAddr::from(([127, 0, 0, 1], 0)),
            ws_url: Some("wss://pbx.example/ws".into()),
            pair_attempts_per_minute: 1000,
            voicemail: VoicemailRules {
                dir: dir.path().join("voicemail"),
                // The disk that this runs on may have less free than a site should have.
                free_to_record: 1,
                free_to_move: 1,
                ..VoicemailRules::default()
            },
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
                voicemail: VoicemailTiming {
                    pause: Duration::from_millis(5),
                    ..VoicemailTiming::default()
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
        let created = response.json();
        if created["applied"] == true {
            // The answer does not wait for voicemail, but tests that look at the files have to.
            until(async || {
                let status = self.admin("GET", "/api/v1/status", Value::Null).await;
                let status = status.json();
                status["pending_changes"] == false || status["asterisk"] == "unreachable"
            })
            .await;
        }
        created
    }

    /// Adds a desk phone and returns its username.
    pub async fn create_device(&self, number: &str) -> String {
        let path = format!("/api/v1/extensions/{number}/devices");
        let response = self.admin("POST", &path, Value::Null).await;
        assert_eq!(response.status, 201, "{response:?}");
        response.json()["device"]["username"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// The mailbox that takes messages for this extension, as Asterisk knows it.
    pub fn mailbox(&self, number: &str) -> String {
        let directory = self.read("generated/directory.conf");
        let (_, entry) = directory.split_once(&format!("[{number}]\n")).unwrap();
        let mut lines = entry.lines().take_while(|line| !line.starts_with('['));
        let mailbox = lines.find_map(|line| line.strip_prefix("voicemail="));
        mailbox.expect("voicemail is on").to_owned()
    }

    /// Someone leaves a message for this extension. Returns its ID here once it is known.
    pub async fn leave(&self, number: &str, sample: &Sample) -> String {
        self.asterisk.leave(&self.mailbox(number), sample);
        let left_at = rfc3339(UNIX_EPOCH + Duration::from_secs(sample.origtime));
        let path = format!("/api/v1/extensions/{number}/voicemail");
        let known = async {
            loop {
                let shown = self.admin("GET", &path, Value::Null).await.json();
                let messages = shown["messages"].as_array().unwrap();
                let found = messages
                    .iter()
                    .find(|message| message["left_at"] == left_at);
                if let Some(message) = found {
                    return message["id"].as_str().unwrap().to_owned();
                }
                sleep(Duration::from_millis(5)).await;
            }
        };
        timeout(PATIENCE, known)
            .await
            .expect("the message is found")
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

/// So many seconds ago, as Asterisk writes it.
pub fn ago(seconds: u64) -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    now.as_secs() - seconds
}

/// A named pipe. Reading it takes for ever, because nobody writes to it.
pub fn make_pipe(path: &Path) {
    let made = Command::new("mkfifo").arg(path).status();
    assert!(made.unwrap().success());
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
    read_answer(stream).await
}

/// A request that has been let in, while its body is still on the way.
pub struct Held {
    stream: TcpStream,
    body: String,
}

impl Held {
    /// The server says "100 Continue" when it starts to wait for the body, which is after it has
    /// checked who is asking.
    pub async fn open(addr: SocketAddr, head: &str, body: &Value) -> Self {
        let body = body.to_string();
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let head = format!(
            "{head}Host: test\r\nConnection: close\r\nContent-Type: application/json\r\n\
             Expect: 100-continue\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        let go_on = "HTTP/1.1 100 Continue\r\n\r\n";
        let mut answer = vec![0; go_on.len()];
        stream.read_exact(&mut answer).await.unwrap();
        assert_eq!(String::from_utf8_lossy(&answer), go_on);
        Self { stream, body }
    }

    pub async fn finish(mut self) -> Response {
        self.stream.write_all(self.body.as_bytes()).await.unwrap();
        read_answer(self.stream).await
    }
}

async fn read_answer(mut stream: TcpStream) -> Response {
    let mut answer = Vec::new();
    // The server may close while there is still unread input, which is an error after the answer.
    let _ = stream.read_to_end(&mut answer).await;
    // Only a recording is not text.
    let answer = String::from_utf8_lossy(&answer);
    let (head, body) = answer.split_once("\r\n\r\n").expect("a complete answer");
    Response {
        status: head[9..12].parse().unwrap(),
        head: head.to_ascii_lowercase(),
        body: body.to_owned(),
    }
}
