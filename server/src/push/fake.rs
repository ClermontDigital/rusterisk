//! Stands in for the servers of Apple and Google. They have certificates for the real names, from
//! an authority that is made for the test, and check what they are sent as the real ones do. All
//! keys are made here.

use std::{
    collections::{HashMap, VecDeque},
    fs,
    future::pending,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use aws_lc_rs::{
    rsa::{KeyPair as RsaKeyPair, KeySize},
    signature::{
        ECDSA_P256_SHA256_FIXED, KeyPair, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey,
        VerificationAlgorithm,
    },
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use http_body_util::{BodyExt, Full};
use hyper::{
    HeaderMap, Request, Response,
    body::{Bytes, Incoming},
    server::conn::http2,
    service::service_fn,
};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer};
use rustls::{
    RootCertStore, ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    net::{TcpListener, TcpStream},
    sync::Notify,
};
use tokio_rustls::TlsAcceptor;

use super::{Network, PushSettings};

pub const APPLE: &str = "api.push.apple.com";
pub const APPLE_SANDBOX: &str = "api.sandbox.push.apple.com";
pub const GOOGLE_TOKENS: &str = "oauth2.googleapis.com";
pub const GOOGLE: &str = "fcm.googleapis.com";

pub const KEY_ID: &str = "ABC123DEFG";
pub const TEAM_ID: &str = "DEF123GHIJ";

#[derive(Clone)]
pub struct Received {
    pub path: String,
    pub headers: HeaderMap,
    pub body: String,
}

impl Received {
    pub fn header(&self, name: &str) -> &str {
        self.headers[name].to_str().unwrap()
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

/// Instead of the usual answer.
#[derive(Clone)]
pub enum Reply {
    Answer(u16, String),
    With(u16, &'static str, String),
    Silence,
    HangUp,
}

pub fn apple_says(status: u16, reason: &str) -> Reply {
    Reply::Answer(status, json!({"reason": reason}).to_string())
}

#[derive(Default)]
pub struct Host {
    pub received: Mutex<Vec<Received>>,
    /// Used up one by one, from the front.
    pub replies: Mutex<VecDeque<Reply>>,
    pub connections: AtomicUsize,
}

impl Host {
    pub fn next(&self, replies: impl IntoIterator<Item = Reply>) {
        self.replies.lock().unwrap().extend(replies);
    }

    pub fn all(&self) -> Vec<Received> {
        self.received.lock().unwrap().clone()
    }

    pub fn count(&self) -> usize {
        self.received.lock().unwrap().len()
    }

    pub fn connections(&self) -> usize {
        self.connections.load(Ordering::Relaxed)
    }
}

/// What the servers know about the keys, and the tokens they have given out.
struct Known {
    apple: Vec<u8>,
    google: Vec<u8>,
    given: AtomicUsize,
}

pub struct Fakes {
    hosts: HashMap<&'static str, Arc<Host>>,
    addrs: HashMap<&'static str, std::net::SocketAddr>,
    roots: RootCertStore,
    pub settings: PushSettings,
    dir: TempDir,
}

impl Fakes {
    pub async fn start() -> Self {
        let authority = rcgen::KeyPair::generate().unwrap();
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let mut roots = RootCertStore::empty();
        roots
            .add(params.self_signed(&authority).unwrap().der().clone())
            .unwrap();
        let authority = Issuer::new(params, authority);

        let dir = tempfile::tempdir().unwrap();
        let apple = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        fs::write(dir.path().join("apple.p8"), apple.serialize_pem()).unwrap();
        let google = RsaKeyPair::generate(KeySize::Rsa2048).unwrap();
        fs::write(dir.path().join("google.json"), service_account(&google)).unwrap();
        let known = Arc::new(Known {
            apple: apple.public_key_raw().to_vec(),
            google: google.public_key().as_ref().to_vec(),
            given: AtomicUsize::new(0),
        });

        let mut fakes = Self {
            hosts: HashMap::new(),
            addrs: HashMap::new(),
            roots,
            settings: PushSettings::default(),
            dir,
        };
        for name in [APPLE, APPLE_SANDBOX, GOOGLE_TOKENS, GOOGLE] {
            let key = rcgen::KeyPair::generate().unwrap();
            let params = CertificateParams::new(vec![name.to_owned()]).unwrap();
            let certificate = params.signed_by(&key, &authority).unwrap();
            let acceptor = acceptor(certificate.der().clone(), &key);
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let host = Arc::new(Host::default());
            fakes.addrs.insert(name, listener.local_addr().unwrap());
            fakes.hosts.insert(name, host.clone());
            tokio::spawn(serve(name, listener, acceptor, host, known.clone()));
        }
        let file = |name| Some(fakes.path(name).to_str().unwrap().to_owned());
        fakes.settings = PushSettings {
            apns_key_file: file("apple.p8"),
            apns_key_id: Some(KEY_ID.into()),
            apns_team_id: Some(TEAM_ID.into()),
            apns_app_id: Some("com.example.phone".into()),
            fcm_key_file: file("google.json"),
        };
        fakes
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// Leads the real names to these servers, and trusts the authority that vouches for them.
    pub fn network(&self) -> Network {
        let mut network = Network::trusting(self.roots.clone());
        network.instead.clone_from(&self.addrs);
        network
    }

    /// One name leads to the server of another.
    pub fn network_with_impostor(&self, name: &'static str, server: &str) -> Network {
        let mut network = self.network();
        network.instead.insert(name, self.addrs[server]);
        network
    }

    /// Trusts only the authorities that everyone does.
    pub fn network_with_real_trust(&self) -> Network {
        let mut network = Network::internet();
        network.instead.clone_from(&self.addrs);
        network
    }

    pub fn host(&self, name: &str) -> &Host {
        &self.hosts[name]
    }
}

fn service_account(key: &RsaKeyPair) -> String {
    use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der};
    let der: Pkcs8V1Der = key.as_der().unwrap();
    let text = STANDARD.encode(der.as_ref());
    let lines: Vec<&str> = text
        .as_bytes()
        .chunks(64)
        .map(|line| std::str::from_utf8(line).unwrap())
        .collect();
    let label = "PRIVATE KEY";
    json!({
        "type": "service_account",
        "project_id": "example-phones",
        "private_key_id": "0123456789abcdef",
        "private_key": format!(
            "-----BEGIN {label}-----\n{}\n-----END {label}-----\n", lines.join("\n")
        ),
        "client_email": "push@example-phones.iam.gserviceaccount.com",
        "client_id": "1",
        // Must not be used: whoever can change the file could collect tokens with it.
        "token_uri": "https://127.0.0.1:1/token",
    })
    .to_string()
}

fn acceptor(certificate: CertificateDer<'static>, key: &rcgen::KeyPair) -> TlsAcceptor {
    let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.serialize_der()));
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key)
        .unwrap();
    config.alpn_protocols = vec![b"h2".to_vec()];
    TlsAcceptor::from(Arc::new(config))
}

async fn serve(
    name: &'static str,
    listener: TcpListener,
    acceptor: TlsAcceptor,
    host: Arc<Host>,
    known: Arc<Known>,
) {
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        host.connections.fetch_add(1, Ordering::Relaxed);
        tokio::spawn(talk(
            name,
            stream,
            acceptor.clone(),
            host.clone(),
            known.clone(),
        ));
    }
}

async fn talk(
    name: &'static str,
    stream: TcpStream,
    acceptor: TlsAcceptor,
    host: Arc<Host>,
    known: Arc<Known>,
) {
    let Ok(stream) = acceptor.accept(stream).await else {
        return;
    };
    let hang_up = Arc::new(Notify::new());
    let service = service_fn(|request: Request<Incoming>| {
        let (host, known, hang_up) = (host.clone(), known.clone(), hang_up.clone());
        async move {
            let (head, body) = request.into_parts();
            let received = Received {
                path: head.uri.path().to_owned(),
                headers: head.headers,
                body: String::from_utf8(body.collect().await?.to_bytes().to_vec()).unwrap(),
            };
            assert_eq!(head.method, "POST");
            assert_eq!(head.uri.host(), Some(name));
            let usual = match name {
                APPLE | APPLE_SANDBOX => apple(&received, &known),
                GOOGLE_TOKENS => google_tokens(&received, &known),
                _ => google(&received, &known),
            };
            host.received.lock().unwrap().push(received);
            let reply = host.replies.lock().unwrap().pop_front();
            let (status, header, body) = match reply {
                None => (usual.0, "", usual.1),
                Some(Reply::Answer(status, body)) => (status, "", body),
                Some(Reply::With(status, header, body)) => (status, header, body),
                Some(Reply::Silence) => pending().await,
                Some(Reply::HangUp) => {
                    hang_up.notify_one();
                    pending().await
                }
            };
            let mut response = Response::builder().status(status);
            if let Some((name, value)) = header.split_once(": ") {
                response = response.header(name, value);
            }
            let response = response.body(Full::new(Bytes::from(body))).unwrap();
            Ok::<_, hyper::Error>(response)
        }
    });
    let mut http = http2::Builder::new(TokioExecutor::new());
    if name == APPLE {
        // As Apple does before it knows us.
        http.max_concurrent_streams(1);
    }
    tokio::select! {
        _ = http.serve_connection(TokioIo::new(stream), service) => {}
        () = hang_up.notified() => {}
    }
}

/// The header and claims of a signed token, if the signature is right.
pub fn verify(
    token: &str,
    algorithm: &'static dyn VerificationAlgorithm,
    key: &[u8],
) -> Option<(Value, Value)> {
    let (text, signature) = token.rsplit_once('.')?;
    let (header, claims) = text.split_once('.')?;
    let decode = |part| URL_SAFE_NO_PAD.decode(part).ok();
    UnparsedPublicKey::new(algorithm, key)
        .verify(text.as_bytes(), &decode(signature)?)
        .ok()?;
    let json = |part| serde_json::from_slice(&decode(part)?).ok();
    Some((json(header)?, json(claims)?))
}

fn is_now(time: &Value) -> bool {
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    time.as_u64().is_some_and(|time| now.abs_diff(time) < 60)
}

fn apple(received: &Received, known: &Known) -> (u16, String) {
    let token = received.header("authorization").strip_prefix("bearer ");
    let valid = token
        .and_then(|token| verify(token, &ECDSA_P256_SHA256_FIXED, &known.apple))
        .is_some_and(|(header, claims)| {
            header == json!({"alg": "ES256", "kid": KEY_ID})
                && claims["iss"] == TEAM_ID
                && is_now(&claims["iat"])
        });
    if valid {
        (200, String::new())
    } else {
        (403, json!({"reason": "InvalidProviderToken"}).to_string())
    }
}

fn google_tokens(received: &Received, known: &Known) -> (u16, String) {
    let start = "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion=";
    let valid = received
        .body
        .strip_prefix(start)
        .and_then(|token| verify(token, &RSA_PKCS1_2048_8192_SHA256, &known.google))
        .is_some_and(|(header, claims)| {
            header == json!({"alg": "RS256", "typ": "JWT", "kid": "0123456789abcdef"})
                && claims["iss"] == "push@example-phones.iam.gserviceaccount.com"
                && claims["scope"] == "https://www.googleapis.com/auth/firebase.messaging"
                && claims["aud"] == "https://oauth2.googleapis.com/token"
                && is_now(&claims["iat"])
                && claims["exp"].as_u64() == claims["iat"].as_u64().map(|iat| iat + 3600)
        });
    if !valid || received.path != "/token" {
        return (400, json!({"error": "invalid_grant"}).to_string());
    }
    let number = known.given.fetch_add(1, Ordering::Relaxed) + 1;
    let answer = json!({
        "access_token": format!("fake-access-{number}"),
        "expires_in": 3599,
        "token_type": "Bearer",
    });
    (200, answer.to_string())
}

fn google(received: &Received, known: &Known) -> (u16, String) {
    let newest = known.given.load(Ordering::Relaxed);
    let is_known = received.header("authorization") == format!("Bearer fake-access-{newest}");
    if !is_known {
        return (
            401,
            json!({"error": {"status": "UNAUTHENTICATED"}}).to_string(),
        );
    }
    let name = "projects/example-phones/messages/1";
    (200, json!({"name": name}).to_string())
}
