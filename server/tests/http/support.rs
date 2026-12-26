use std::{
    fs,
    io::ErrorKind,
    net::SocketAddrV4,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime},
};

use ::types::Timestamp;
use preface::{Preface, Tls};
use rusterisk_server::{
    config::{Config, Timing},
    engine::EngineTiming,
    http::listener::WebUsers,
    server::{Ended, Server},
    voicemail::{VoicemailRules, VoicemailTiming},
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::UnixStream,
    time::{sleep, timeout},
};

use crate::fake_engine::FakeEngine;

/// Long enough for a busy machine. Nothing waits this long when it works.
pub const PATIENCE: Duration = Duration::from_secs(20);

/// Where a client is, unless the test says something else.
pub const HERE: &str = "127.0.0.1";

/// A user that nobody here is.
pub const NOBODY: u32 = 65_533;

pub struct TestServer {
    server: Option<Server>,
    pub engine: FakeEngine,
    pub config: Config,
    dir: TempDir,
}

impl TestServer {
    /// The service with a call engine that is up and connected.
    pub async fn start() -> Self {
        Self::with(|_| {}).await
    }

    pub async fn with(change: impl FnOnce(&mut Config)) -> Self {
        let test = Self::without_engine(change).await;
        test.engine.start_again();
        test.until_status("connected", false).await;
        test
    }

    /// The same, but the engine was never started.
    pub async fn without_engine(change: impl FnOnce(&mut Config)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["voicemail", "trial", "machine"] {
            fs::create_dir(dir.path().join(folder)).unwrap();
        }
        fs::write(dir.path().join("machine/machine"), "one\n").unwrap();
        let engine = FakeEngine::stopped(dir.path());
        let mut config = Config {
            data_dir: dir.path().join("data"),
            engine_socket: engine.socket().into(),
            web_socket: dir.path().join("web.sock"),
            trial_dir: dir.path().join("trial"),
            machine_dir: dir.path().join("machine"),
            problem_dir: dir.path().join("problem"),
            // The kernel sees that the tests and the server are the same user.
            web_users: WebUsers {
                front: fs::metadata(dir.path()).unwrap().uid(),
                own: NOBODY,
            },
            name: "test".parse().ok(),
            ws_url: Some("wss://pbx.example/ws".into()),
            pair_attempts_per_minute: 1000,
            voicemail: VoicemailRules {
                is_available: true,
                dir: dir.path().join("voicemail"),
                // The disk that this runs on may have less free than a site should have.
                free_to_record: 1,
                ..VoicemailRules::default()
            },
            timing: Timing {
                engine: EngineTiming {
                    wait: PATIENCE,
                    retry_first: Duration::from_millis(10),
                    retry_longest: Duration::from_millis(50),
                    ..EngineTiming::default()
                },
                voicemail: VoicemailTiming {
                    look_every: Duration::from_millis(20),
                    try_again: Duration::from_millis(20),
                    pause: Duration::from_millis(5),
                },
                request: PATIENCE * 2,
                ..Timing::default()
            },
            ..Config::default()
        };
        change(&mut config);
        Self {
            server: Some(Server::start(config.clone()).await.unwrap()),
            engine,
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

    /// Waits until it has to start anew.
    pub async fn ended(&mut self) -> Ended {
        let server = self.server.as_mut().expect("a running server");
        let ended = timeout(PATIENCE, server.failed()).await;
        ended.expect("it ends by itself")
    }

    /// A connection of a client on this machine, as the front passes it on.
    pub async fn connect(&self) -> UnixStream {
        self.connect_for(HERE).await
    }

    pub async fn connect_for(&self, client: &str) -> UnixStream {
        let mut stream = self.knock().await;
        stream
            .write_all(first_line(client).as_bytes())
            .await
            .unwrap();
        stream
    }

    /// Without the first line.
    pub async fn knock(&self) -> UnixStream {
        UnixStream::connect(&self.config.web_socket).await.unwrap()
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
        exchange(self.connect().await, request.as_bytes()).await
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

    /// What the engine knows about this extension.
    pub fn extension(&self, number: &str) -> Option<link::Extension> {
        let extensions = self.engine.site()?.extensions;
        let mut extensions = extensions.into_iter();
        extensions.find(|extension| extension.number.as_str() == number)
    }

    /// Whether the engine has this device.
    pub fn knows(&self, username: &str) -> bool {
        has_device(&self.engine.site().expect("a site"), username)
    }

    /// Where the engine puts messages for this extension.
    pub fn folder(&self, number: &str) -> PathBuf {
        let extension = self.engine.id_of(number);
        self.path("voicemail").join(extension.to_string())
    }

    /// Someone leaves a message for this extension. Comes back once it can be seen.
    pub async fn leave(&self, number: &str, message: &Message) {
        message.put(&self.folder(number));
        let path = format!("/api/v1/extensions/{number}/voicemail");
        until(async || {
            let shown = self.admin("GET", &path, Value::Null).await.json();
            let messages = shown["messages"].as_array().unwrap();
            messages.iter().any(|shown| shown["id"] == message.id)
        })
        .await;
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

    pub async fn until_status(&self, engine: &str, pending: bool) {
        until(async || {
            let status = self.admin("GET", "/api/v1/status", Value::Null).await;
            let status = status.json();
            assert_eq!(status["pending"].is_object(), status["pending_changes"]);
            status["engine"] == engine && status["pending_changes"] == pending
        })
        .await;
    }
}

pub fn has_device(site: &link::Site, username: &str) -> bool {
    let mut devices = site.extensions.iter().flat_map(|e| &e.devices);
    devices.any(|device| device.id.as_str() == username)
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

/// The size of the recording that comes with each message.
pub const RECORDING: usize = 44 + 2 * 16_000;

/// A message as the engine keeps it. `docs/ARCHITECTURE.md` describes the files.
pub struct Message {
    pub id: String,
    pub sheet: Value,
}

impl Message {
    /// It was left so many minutes ago.
    pub fn new(n: u32, minutes: u64) -> Self {
        let left_at = SystemTime::now() - Duration::from_secs(minutes * 60);
        Self {
            id: format!("{n:032x}"),
            sheet: json!({
                "left_at": Timestamp::try_from(left_at).unwrap(),
                "seconds": 2,
                "number": "0299990000",
                "device": null,
                "heard": false,
            }),
        }
    }

    pub fn put(&self, folder: &Path) {
        fs::create_dir_all(folder).unwrap();
        // Nobody looks into the sound here.
        let sound = folder.join(format!("{}.wav", self.id));
        fs::write(sound, vec![0; RECORDING]).unwrap();
        self.write_sheet(folder);
    }

    /// Writes the part that says whether it was heard, as the engine does: never half of it.
    pub fn write_sheet(&self, folder: &Path) {
        let new = folder.join("new");
        fs::write(&new, self.sheet.to_string()).unwrap();
        fs::rename(new, folder.join(format!("{}.json", self.id))).unwrap();
    }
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

    /// Whether the call engine uses the change that this is the answer to.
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
        assert!(error["message"].as_str().is_some_and(|m| !m.is_empty()));
        // Besides those two, only what it is about.
        let known = ["code", "message", "field", "row", "rule"];
        assert!(error.keys().all(|name| known.contains(&&**name)), "{json}");
        error["code"].as_str().unwrap().to_owned()
    }

    /// The code of an error, with what stands beside it.
    pub fn refusal(&self) -> (u16, Value) {
        let mut error = self.json()["error"].clone();
        let message = error.as_object_mut().unwrap().remove("message").unwrap();
        assert!(message.as_str().unwrap().ends_with('.'), "{message}");
        (self.status, error)
    }
}

/// What the front writes in front of a connection.
pub fn first_line(client: &str) -> String {
    preface::write(Preface {
        client: SocketAddrV4::new(client.parse().unwrap(), 50_000),
        tls: Tls::V1_3,
    })
}

/// Sends bytes exactly as given, so that tests can send what no HTTP client would. The server does
/// not wait for the rest of what it refuses, and then its answer is there all the same.
pub async fn exchange(mut stream: impl AsyncRead + AsyncWrite + Unpin, request: &[u8]) -> Response {
    if let Err(error) = stream.write_all(request).await {
        assert_eq!(error.kind(), ErrorKind::BrokenPipe, "{error}");
    }
    read_answer(stream).await
}

/// A request that has been let in, while its body is still on the way.
pub struct Held {
    stream: UnixStream,
    body: String,
}

impl Held {
    /// The server says "100 Continue" when it starts to wait for the body, which is after it has
    /// checked who is asking.
    pub async fn open(mut stream: UnixStream, head: &str, body: &Value) -> Self {
        let body = body.to_string();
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

async fn read_answer(mut stream: impl AsyncRead + Unpin) -> Response {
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
