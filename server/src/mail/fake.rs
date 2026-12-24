//! Stands in for a mail server. It speaks SMTP as RFC 5321 describes it, with STARTTLS and signing
//! in, and has a certificate from an authority that is made for the test.

use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use base64::{Engine, engine::general_purpose::STANDARD};
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use rustls::{
    ServerConfig,
    pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer},
};
use tempfile::TempDir;
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};
use tokio_rustls::TlsAcceptor;

use super::{Encryption, MailServer, MailSettings};
use crate::types::MailAddress;

pub const USER: &str = "voicemail";

/// What the server is like today.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mood {
    Good,
    /// Takes the connection and says nothing.
    Silent,
    /// Takes the whole mail and then says nothing.
    SilentAtTheEnd,
    /// The same, but only about a mail with this in it.
    SilentAbout(&'static str),
    HangsUp,
    /// Takes the whole mail and is then gone.
    HangsUpAtTheEnd,
    Busy,
    WithoutTls,
    RefusesRecipients,
    RefusesSignIns,
}

#[derive(Debug, Clone)]
pub struct Received {
    pub from: String,
    pub to: Vec<String>,
    /// Who signed in, and with what.
    pub user: Option<(String, String)>,
    pub text: String,
}

impl Received {
    pub fn header(&self, name: &str) -> &str {
        let start = format!("{name}: ");
        let mut found = self.text.lines().take_while(|line| !line.is_empty());
        let line = found.find(|line| line.starts_with(&start));
        &line.unwrap_or_else(|| panic!("no {name} in {}", self.text))[start.len()..]
    }

    /// The key in the link, if the mail has one.
    pub fn key(&self, what: &str) -> Option<String> {
        // A long line is broken up with a mark at its end.
        let text = self.text.replace("=\r\n", "").replace("=3D", "=");
        let (_, rest) = text.split_once(&format!("/voicemail#{what}="))?;
        Some(rest.chars().take_while(char::is_ascii_hexdigit).collect())
    }
}

pub struct FakeServer {
    shared: Arc<Shared>,
    port: u16,
    encryption: Encryption,
    dir: TempDir,
}

struct Shared {
    mood: Mutex<Mood>,
    received: Mutex<Vec<Received>>,
    connections: AtomicUsize,
    /// Anything about a mail that came before the encryption.
    in_the_clear: AtomicUsize,
    tls: TlsAcceptor,
    encryption: Encryption,
}

impl FakeServer {
    pub async fn start() -> Self {
        Self::with(Encryption::StartTls, "localhost").await
    }

    /// The certificate is for this name. The server is always at `localhost`.
    pub async fn with(encryption: Encryption, name: &str) -> Self {
        let authority = KeyPair::generate().unwrap();
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let certificate = params.self_signed(&authority).unwrap();
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("ca.pem"), certificate.pem()).unwrap();
        fs::write(
            dir.path().join("password"),
            crate::random::alphanumeric(20) + "\n",
        )
        .unwrap();
        let authority = Issuer::new(params, authority);
        let key = KeyPair::generate().unwrap();
        let params = CertificateParams::new([name.to_owned()]).unwrap();
        let certificate = params.signed_by(&key, &authority).unwrap();
        let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.serialize_der()));
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![certificate.der().clone()], key)
            .unwrap();

        let shared = Arc::new(Shared {
            mood: Mutex::new(Mood::Good),
            received: Mutex::default(),
            connections: AtomicUsize::new(0),
            in_the_clear: AtomicUsize::new(0),
            tls: Arc::new(config).into(),
            encryption,
        });
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = shared.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                server.connections.fetch_add(1, Ordering::Relaxed);
                let server = server.clone();
                tokio::spawn(async move { server.talk(stream).await });
            }
        });
        Self {
            shared,
            port,
            encryption,
            dir,
        }
    }

    /// The settings of a site that uses this server.
    pub fn settings(&self) -> MailSettings {
        let path = |name| Some(self.dir.path().join(name).display().to_string());
        MailSettings {
            is_wanted: true,
            server: Some(MailServer {
                host: "localhost".into(),
                port: self.port,
            }),
            encryption: self.encryption,
            user: Some(USER.into()),
            password_file: path("password"),
            ca_file: path("ca.pem"),
            from: MailAddress::parse("voicemail@office.example").ok(),
            warnings: None,
        }
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    pub fn is(&self, mood: Mood) {
        *self.shared.mood.lock().unwrap() = mood;
    }

    pub fn received(&self) -> Vec<Received> {
        self.shared.received.lock().unwrap().clone()
    }

    pub fn subjects(&self) -> Vec<String> {
        let received = self.received();
        received
            .iter()
            .map(|mail| mail.header("Subject").to_owned())
            .collect()
    }

    pub fn connections(&self) -> usize {
        self.shared.connections.load(Ordering::Relaxed)
    }

    pub fn heard_in_the_clear(&self) -> usize {
        self.shared.in_the_clear.load(Ordering::Relaxed)
    }
}

impl Shared {
    fn mood(&self) -> Mood {
        *self.mood.lock().unwrap()
    }

    async fn talk(&self, stream: TcpStream) -> Option<()> {
        match self.mood() {
            Mood::Silent => std::future::pending().await,
            Mood::HangsUp => return None,
            _ => {}
        }
        let stream = match self.encryption {
            Encryption::Tls => stream,
            Encryption::StartTls => self.session(stream, false, true).await?,
        };
        let stream = self.tls.accept(stream).await.ok()?;
        // After STARTTLS, a server says nothing until it is asked.
        let greets = self.encryption == Encryption::Tls;
        self.session(stream, true, greets).await.map(|_| ())
    }

    /// Gives the stream back when it is time for encryption.
    async fn session<S>(&self, stream: S, is_encrypted: bool, greets: bool) -> Option<S>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let mut stream = BufReader::new(stream);
        if greets {
            let greeting = match self.mood() {
                Mood::Busy => "421 mail.example is busy\r\n",
                _ => "220 mail.example ESMTP\r\n",
            };
            stream.write_all(greeting.as_bytes()).await.ok()?;
        }
        let mut mail = Received {
            from: String::new(),
            to: Vec::new(),
            user: None,
            text: String::new(),
        };
        loop {
            let mut line = String::new();
            if stream.read_line(&mut line).await.ok()? == 0 {
                return None;
            }
            let line = line.trim_end();
            let is_about_a_mail = ["AUTH", "MAIL", "RCPT", "DATA"]
                .iter()
                .any(|c| line.starts_with(c));
            if is_about_a_mail && !is_encrypted {
                self.in_the_clear.fetch_add(1, Ordering::Relaxed);
            }
            let answer = if line.starts_with("EHLO ") {
                match (is_encrypted, self.mood()) {
                    (true, _) => "250-mail.example\r\n250-AUTH PLAIN LOGIN\r\n250 8BITMIME",
                    (false, Mood::WithoutTls) => "250-mail.example\r\n250 AUTH PLAIN LOGIN",
                    (false, _) => "250-mail.example\r\n250 STARTTLS",
                }
            } else if line == "STARTTLS" {
                stream.write_all(b"220 go ahead\r\n").await.ok()?;
                return Some(stream.into_inner());
            } else if let Some(proof) = line.strip_prefix("AUTH PLAIN ") {
                mail.user = signed_in(proof);
                match self.mood() {
                    Mood::RefusesSignIns => "535 5.7.8 not for sam@office.example",
                    _ => "235 welcome",
                }
            } else if let Some(from) = line.strip_prefix("MAIL FROM:") {
                mail.from = address(from);
                "250 ok"
            } else if let Some(to) = line.strip_prefix("RCPT TO:") {
                mail.to.push(address(to));
                match self.mood() {
                    Mood::RefusesRecipients => "550 5.1.1 sam@office.example is unknown here",
                    _ => "250 ok",
                }
            } else if line == "DATA" {
                stream.write_all(b"354 go ahead\r\n").await.ok()?;
                mail.text = text(&mut stream).await?;
                self.received.lock().unwrap().push(mail.clone());
                match self.mood() {
                    Mood::SilentAtTheEnd => std::future::pending().await,
                    Mood::SilentAbout(word) if mail.text.contains(word) => {
                        std::future::pending().await
                    }
                    Mood::HangsUpAtTheEnd => return None,
                    _ => "250 taken",
                }
            } else if line == "QUIT" {
                "221 bye"
            } else {
                "250 ok"
            };
            stream
                .write_all(format!("{answer}\r\n").as_bytes())
                .await
                .ok()?;
        }
    }
}

/// A lone dot ends it, and any other line with a dot in front has one more.
async fn text(stream: &mut (impl AsyncBufReadExt + Unpin)) -> Option<String> {
    let mut text = String::new();
    loop {
        let mut line = String::new();
        if stream.read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        if line == ".\r\n" {
            return Some(text);
        }
        text += line.strip_prefix('.').unwrap_or(&line);
    }
}

fn address(path: &str) -> String {
    let path = path.split(' ').next().unwrap();
    path.trim_matches(['<', '>']).to_owned()
}

fn signed_in(proof: &str) -> Option<(String, String)> {
    let proof = String::from_utf8(STANDARD.decode(proof).unwrap()).unwrap();
    let mut parts = proof.split('\0').skip(1);
    Some((parts.next()?.to_owned(), parts.next()?.to_owned()))
}
