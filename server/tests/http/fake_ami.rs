//! Stands in for Asterisk: speaks AMI over TCP, and reads the generated files like Asterisk does.

use std::{
    collections::HashMap,
    fs,
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpSocket, TcpStream},
    task::{JoinHandle, JoinSet},
};

#[derive(Default)]
pub struct Shared {
    generated: PathBuf,
    /// Every action received, in order, with its headers.
    pub actions: Mutex<Vec<HashMap<String, String>>>,
    /// The device file as it was at the last reload: what this Asterisk knows.
    pub devices: Mutex<String>,
    /// Only read at the start, as the real one does.
    secret: Mutex<String>,
    pub refuse_reload: AtomicBool,
    pub ignore_everything: AtomicBool,
}

pub struct FakeAmi {
    pub addr: SocketAddr,
    pub shared: Arc<Shared>,
    task: Option<JoinHandle<()>>,
}

impl FakeAmi {
    /// Keeps the port reserved but answers nothing until `start`.
    pub fn stopped(generated: PathBuf) -> Self {
        // Binding without listening gives a free port that refuses connections.
        let socket = reusable();
        socket.bind(([127, 0, 0, 1], 0).into()).unwrap();
        let addr = socket.local_addr().unwrap();
        Self {
            addr,
            shared: Arc::new(Shared {
                generated,
                ..Shared::default()
            }),
            task: None,
        }
    }

    pub fn start(&mut self) {
        let socket = reusable();
        socket.bind(self.addr).unwrap();
        let listener = socket.listen(16).unwrap();
        // Asterisk reads its files when it starts, without being told.
        self.shared.read_secret();
        self.shared.read_files();
        self.task = Some(tokio::spawn(accept(listener, self.shared.clone())));
    }

    /// Drops the listener and every connection at once, like a container being killed.
    pub async fn stop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
    }

    pub fn count(&self, action: &str) -> usize {
        let actions = self.shared.actions.lock().unwrap();
        actions.iter().filter(|a| a["Action"] == action).count()
    }

    pub fn knows(&self, text: &str) -> bool {
        self.shared.devices.lock().unwrap().contains(text)
    }
}

fn reusable() -> TcpSocket {
    let socket = TcpSocket::new_v4().unwrap();
    socket.set_reuseaddr(true).unwrap();
    socket
}

impl Shared {
    fn read_files(&self) {
        let text = fs::read_to_string(self.generated.join("pjsip_devices.conf"));
        *self.devices.lock().unwrap() = text.unwrap_or_default();
    }

    fn read_secret(&self) {
        let text = fs::read_to_string(self.generated.join("manager_users.conf")).unwrap();
        assert!(text.contains("[rusterisk]"));
        let line = text.lines().find_map(|line| line.strip_prefix("secret="));
        *self.secret.lock().unwrap() = line.unwrap().to_owned();
    }
}

async fn accept(listener: TcpListener, shared: Arc<Shared>) {
    let mut connections = JoinSet::new();
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        connections.spawn(talk(stream, shared.clone()));
    }
}

/// Ends when the other side goes away, whatever it was doing.
async fn talk(stream: TcpStream, shared: Arc<Shared>) -> Option<()> {
    let mut stream = BufReader::new(stream);
    stream
        .write_all(b"Asterisk Call Manager/11.0.0\r\n")
        .await
        .ok()?;
    let mut signed_in = false;
    loop {
        let action = read_action(&mut stream).await?;
        shared.actions.lock().unwrap().push(action.clone());
        if shared.ignore_everything.load(Ordering::Relaxed) {
            continue;
        }
        let id = &action["ActionID"];
        let answer = match action["Action"].as_str() {
            "Login" => {
                signed_in = action["Username"] == "rusterisk"
                    && action["Secret"] == *shared.secret.lock().unwrap();
                if signed_in {
                    ("Success", "Message: Authentication accepted")
                } else {
                    ("Error", "Message: Authentication failed")
                }
            }
            _ if !signed_in => ("Error", "Message: Permission denied"),
            "Ping" => ("Success", "Ping: Pong\r\nTimestamp: 1.000000"),
            "Reload" if action["Module"] != "res_pjsip.so" => ("Error", "Message: No such module"),
            "Reload" if shared.refuse_reload.load(Ordering::Relaxed) => {
                ("Error", "Message: A reload is in progress")
            }
            "Reload" => {
                shared.read_files();
                ("Success", "Message: Module Reloaded")
            }
            _ => ("Error", "Message: Invalid/unknown command"),
        };
        let (response, rest) = answer;
        // Events can arrive at any time, so put one in front of every answer.
        let text = format!(
            "Event: UserEvent\r\nPrivilege: user,all\r\nUserEvent: Noise\r\n\r\n\
             Response: {response}\r\nActionID: {id}\r\n{rest}\r\n\r\n"
        );
        stream.write_all(text.as_bytes()).await.ok()?;
        if !signed_in {
            return None;
        }
    }
}

async fn read_action(stream: &mut BufReader<TcpStream>) -> Option<HashMap<String, String>> {
    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        if stream.read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        let line = line.strip_suffix("\r\n").expect("lines end in CR LF");
        if line.is_empty() {
            return Some(headers);
        }
        let (name, value) = line.split_once(": ").expect("Name: value");
        let earlier = headers.insert(name.to_owned(), value.to_owned());
        assert!(earlier.is_none(), "{name} was sent twice");
    }
}
