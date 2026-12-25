//! An authority for tests, on this machine. It answers as RFC 8555 says, looks at the proof as a
//! real one does, and signs certificates that nobody trusts. A test can put another answer in the
//! place of each one, and can look at what was asked.

// Not every test needs all of it. And a test has addresses of this machine, and no names.
#![allow(
    dead_code,
    clippy::disallowed_methods,
    clippy::indexing_slicing,
    clippy::unwrap_used
)]

use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    thread,
    time::{Duration, Instant, SystemTime},
};

use base64::prelude::{BASE64_URL_SAFE_NO_PAD, Engine};
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DistinguishedName, DnType, IsCa, Issuer,
    KeyPair, PKCS_ECDSA_P256_SHA256, PublicKeyData, SignatureAlgorithm,
};
use rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    crypto::aws_lc_rs::default_provider,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, pem::PemObject},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// What an authority says about a problem. It may never be in a log of ours.
pub const DETAIL: &str = "WRITTEN BY THE AUTHORITY";
/// The end of every kind of problem that has a name.
const PROBLEM: &str = "urn:ietf:params:acme:error:";
const DAY: u64 = 24 * 60 * 60;

/// What is said in the place of the usual answer.
#[derive(Clone)]
pub enum Instead {
    /// A status, one more line in the head, and a text.
    Says(u16, String, String),
    /// Nothing, for as long as somebody waits.
    Nothing,
    /// The usual status, and a text that never ends.
    NoEnd,
}

/// The key that a new certificate is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum For {
    TheRequest,
    Somebody,
}

/// How the authority is. A test changes it between two orders.
pub struct How {
    /// By the door that is asked: `directory`, `nonce`, `account`, `order`, `name`, `ready`,
    /// `state`, `finish` or `certificate`.
    pub instead: HashMap<&'static str, Instead>,
    /// It does not take the proof, with this kind of problem.
    pub refuses: Option<&'static str>,
    /// It remembers an earlier proof, so it asks for none.
    pub remembers: bool,
    /// What the next certificate says.
    pub name: String,
    pub begins: u64,
    pub ends: u64,
    pub key: For,
    /// What comes after the chain, which can be anything.
    pub after: String,
    /// Empty lines make the answer with the certificate so long at least.
    pub length: usize,
}

/// What was asked and seen.
#[derive(Default)]
pub struct Seen {
    /// The doors, in this order.
    pub doors: Vec<String>,
    /// What `watched` said when an order was made.
    pub at_orders: Vec<Option<String>>,
    /// The proofs, as they were when the authority was told to look.
    pub proofs: Vec<String>,
    /// How old each of them was then.
    pub ages: Vec<Duration>,
    /// What each new order asked for.
    pub orders: Vec<Value>,
    /// The certificates that it gave out.
    pub given: Vec<String>,
    /// The hash of the key of the account that asked last.
    pub account: String,
    /// How far the last order has come.
    is_proved: bool,
    is_given: bool,
}

struct Shared {
    how: Mutex<How>,
    seen: Mutex<Seen>,
    root: CertifiedIssuer<'static, KeyPair>,
    base: String,
    proof: PathBuf,
    /// A file that is read when an order is made.
    watched: PathBuf,
}

pub struct StandIn {
    /// Where it says what it can be asked.
    pub directory: String,
    /// The root of its own certificate, and of those that it gives out.
    pub root: String,
    shared: Arc<Shared>,
}

fn key() -> KeyPair {
    KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap()
}

/// The second since 1970 that it is now.
pub fn now() -> u64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    since.unwrap().as_secs()
}

/// The key in a request for a certificate. It has to be for the curve P-256.
struct Asked(Vec<u8>);

impl Asked {
    fn of(request: &[u8]) -> Self {
        // An elliptic curve, P-256, and a point on it that is written out.
        let before = [
            0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06,
            0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
        ];
        let found = request.windows(before.len()).position(|at| at == before);
        let from = found.expect("the key in the request is not for P-256") + before.len();
        Self(request[from..from + 65].to_vec())
    }
}

impl PublicKeyData for Asked {
    fn der_bytes(&self) -> &[u8] {
        &self.0
    }

    fn algorithm(&self) -> &'static SignatureAlgorithm {
        &PKCS_ECDSA_P256_SHA256
    }
}

fn has(bytes: &[u8], part: &[u8]) -> bool {
    bytes.windows(part.len()).any(|at| at == part)
}

/// A name as a certificate and a request have it.
fn named(name: &str) -> Vec<u8> {
    let length = u8::try_from(name.len()).unwrap();
    [&[0x82, length][..], name.as_bytes()].concat()
}

impl StandIn {
    /// `proof` is the file with the proof, and `watched` one that is read when an order is made.
    pub fn new(name: &str, proof: PathBuf, watched: PathBuf) -> Self {
        let mut root = CertificateParams::default();
        root.distinguished_name = DistinguishedName::new();
        root.distinguished_name
            .push(DnType::CommonName, "a root for tests");
        root.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let root = CertifiedIssuer::self_signed(root, key()).unwrap();
        let own = key();
        let issuer: &Issuer<'static, KeyPair> = &root;
        let certificate = CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
        let certificate = certificate.signed_by(&own, issuer).unwrap();
        let config = ServerConfig::builder_with_provider(Arc::new(default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![certificate.der().clone()],
                PrivatePkcs8KeyDer::from(own.serialize_der()).into(),
            )
            .unwrap();
        let config = Arc::new(config);

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = format!("https://localhost:{port}");
        let how = How {
            instead: HashMap::new(),
            refuses: None,
            remembers: false,
            name: name.to_owned(),
            begins: now() - 3600,
            ends: now() - 3600 + 90 * DAY,
            key: For::TheRequest,
            after: String::new(),
            length: 0,
        };
        let shared = Arc::new(Shared {
            how: Mutex::new(how),
            seen: Mutex::default(),
            root,
            base: base.clone(),
            proof,
            watched,
        });
        let stand_in = Self {
            directory: format!("{base}/directory"),
            root: shared.root.pem(),
            shared: Arc::clone(&shared),
        };
        // It ends with the program of the tests.
        thread::spawn(move || {
            for tcp in listener.incoming() {
                let (shared, config) = (Arc::clone(&shared), Arc::clone(&config));
                thread::spawn(move || shared.serve(tcp.unwrap(), config));
            }
        });
        stand_in
    }

    pub fn how(&self) -> MutexGuard<'_, How> {
        self.shared.how.lock().unwrap()
    }

    pub fn seen(&self) -> MutexGuard<'_, Seen> {
        self.shared.seen.lock().unwrap()
    }

    /// Another answer at one door, from now on.
    pub fn instead(&self, door: &'static str, answer: Instead) {
        self.how().instead.insert(door, answer);
    }

    /// The answer of an authority that has a problem of this kind.
    pub fn problem(kind: &str) -> Instead {
        let problem = json!({"type": format!("{PROBLEM}{kind}"), "detail": DETAIL, "status": 403});
        Instead::Says(403, String::new(), problem.to_string())
    }
}

/// A question: the door, and what was signed.
struct Question {
    door: String,
    head: Value,
    asks: Value,
}

fn decoded(part: &Value) -> Value {
    let bytes = BASE64_URL_SAFE_NO_PAD
        .decode(part.as_str().unwrap())
        .unwrap();
    // Some questions have no content.
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

fn question(from: &mut impl BufRead) -> Option<Question> {
    let mut line = String::new();
    from.read_line(&mut line).ok()?;
    let door = line.split(' ').nth(1)?.trim_start_matches('/').to_owned();
    let mut length = 0;
    loop {
        line.clear();
        from.read_line(&mut line).ok()?;
        let Some((name, value)) = line.trim().split_once(':') else {
            break;
        };
        if name.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    from.read_exact(&mut body).ok()?;
    let signed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let part = |name: &str| signed.get(name).map_or(Value::Null, decoded);
    Some(Question {
        door,
        head: part("protected"),
        asks: part("payload"),
    })
}

impl Shared {
    fn serve(&self, tcp: TcpStream, config: Arc<ServerConfig>) {
        let tls = ServerConnection::new(config).unwrap();
        let mut stream = BufReader::new(StreamOwned::new(tls, tcp));
        // A client that does not take our certificate says nothing.
        let Some(question) = question(&mut stream) else {
            return;
        };
        let instead = self
            .how
            .lock()
            .unwrap()
            .instead
            .get(question.door.as_str())
            .cloned();
        let (status, more, body) = match instead {
            None => self.answer(&question),
            Some(answer) => {
                self.seen.lock().unwrap().doors.push(question.door);
                match answer {
                    Instead::Says(status, more, body) => (status, more, body),
                    Instead::Nothing => {
                        // Until the other side has gone.
                        let _ = stream.read(&mut [0]);
                        return;
                    }
                    Instead::NoEnd => {
                        let out = stream.get_mut();
                        let head = "HTTP/1.1 200 OK\r\nReplay-Nonce: more\r\n\r\n";
                        let _ = out.write_all(head.as_bytes());
                        while out.write_all(&[b' '; 4096]).is_ok() {}
                        return;
                    }
                }
            }
        };
        let length = body.len();
        let head = format!(
            "HTTP/1.1 {status} So\r\nReplay-Nonce: once\r\nContent-Length: {length}\r\n{more}\r\n"
        );
        let out = stream.get_mut();
        let _ = out.write_all([head.as_bytes(), body.as_bytes()].concat().as_slice());
        out.conn.send_close_notify();
        let _ = out.flush();
    }

    fn answer(&self, question: &Question) -> (u16, String, String) {
        let how = self.how.lock().unwrap();
        let mut seen = self.seen.lock().unwrap();
        seen.doors.push(question.door.clone());
        let base = &self.base;
        let to = |door: &str| format!("{base}/{door}");
        let order = |status: &str| {
            json!({
                "status": status,
                "authorizations": [to("name")],
                "finalize": to("finish"),
                "certificate": (status == "valid").then(|| to("certificate")),
            })
        };
        let status = if seen.is_given {
            "valid"
        } else if seen.is_proved && how.refuses.is_some() {
            "invalid"
        } else if seen.is_proved || how.remembers {
            "ready"
        } else {
            "pending"
        };
        let answer = match question.door.as_str() {
            "directory" => json!({
                "newNonce": to("nonce"),
                "newAccount": to("account"),
                "newOrder": to("order"),
                "meta": {"profiles": {"classic": "as always"}},
            }),
            "nonce" => return (200, String::new(), String::new()),
            "account" => {
                assert_eq!(question.asks["termsOfServiceAgreed"], true);
                let part = |name: &str| question.head["jwk"][name].as_str().unwrap().to_owned();
                // As RFC 7638 writes it.
                let (x, y) = (part("x"), part("y"));
                let text = format!(r#"{{"crv":"P-256","kty":"EC","x":"{x}","y":"{y}"}}"#);
                seen.account = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(text));
                let location = format!("Location: {}\r\n", to("me"));
                return (201, location, json!({"status": "valid"}).to_string());
            }
            "order" => {
                seen.orders.push(question.asks.clone());
                (seen.is_proved, seen.is_given) = (false, false);
                seen.at_orders.push(fs::read_to_string(&self.watched).ok());
                let location = format!("Location: {}\r\n", to("state"));
                let status = if how.remembers { "ready" } else { "pending" };
                return (201, location, order(status).to_string());
            }
            "name" | "ready" => {
                if question.door == "ready" {
                    let age = fs::metadata(&self.proof).unwrap().modified().unwrap();
                    seen.ages.push(age.elapsed().unwrap());
                    let proof = fs::read_to_string(&self.proof).unwrap();
                    is_right(&proof, &how.name, &seen.account);
                    seen.proofs.push(proof);
                    seen.is_proved = true;
                }
                let error = how.refuses.filter(|_| seen.is_proved).map(|kind| {
                    json!({"type": format!("{PROBLEM}{kind}"), "detail": DETAIL, "status": 403})
                });
                let status = match (&error, how.remembers) {
                    (Some(_), _) => "invalid",
                    (None, true) => "valid",
                    (None, false) => "pending",
                };
                // The answer at `ready` is the way of proving alone, and not yet what came of it.
                let ways = |status, error| {
                    json!({
                        "type": "tls-alpn-01", "url": to("ready"), "token": TOKEN,
                        "status": status, "error": error,
                    })
                };
                if question.door == "ready" {
                    ways("processing", None)
                } else {
                    json!({
                        "identifier": {"type": "dns", "value": how.name},
                        "status": status,
                        "challenges": [
                            {"type": "http-01", "url": to("none"), "token": "no",
                             "status": "pending"},
                            ways(status, error),
                        ],
                    })
                }
            }
            "state" => order(status),
            "finish" => {
                let request = question.asks["csr"].as_str().unwrap();
                let request = BASE64_URL_SAFE_NO_PAD.decode(request).unwrap();
                assert!(has(&request, &named(&how.name)) || how.name == "other.example");
                let certificate = self.certificate(&how, &Asked::of(&request));
                seen.given.push(certificate);
                seen.is_given = true;
                order("processing")
            }
            "certificate" => {
                let mut text = [seen.given.last().unwrap(), how.after.as_str()].concat();
                let more = how.length.saturating_sub(text.len());
                text.push_str(&"\n".repeat(more));
                return (200, String::new(), text);
            }
            _ => return (404, String::new(), String::new()),
        };
        (200, String::new(), answer.to_string())
    }

    fn certificate(&self, how: &How, asked: &Asked) -> String {
        let mut params = CertificateParams::new(vec![how.name.clone()]).unwrap();
        params.distinguished_name = DistinguishedName::new();
        params.not_before = rcgen::date_time_ymd(1970, 1, 1) + Duration::from_secs(how.begins);
        params.not_after = rcgen::date_time_ymd(1970, 1, 1) + Duration::from_secs(how.ends);
        let issuer: &Issuer<'static, KeyPair> = &self.root;
        let certificate = match how.key {
            For::TheRequest => params.signed_by(asked, issuer),
            For::Somebody => params.signed_by(&key(), issuer),
        };
        [certificate.unwrap().pem(), self.root.pem()].concat()
    }
}

/// What the authority wants to have proved.
const TOKEN: &str = "evaGxfADs6pSRb2LAv9IZf17Dt3juxGJ-PCt92wr-oA";

/// Looks at a proof as RFC 8737 says: a certificate for the name and for nothing else, with the
/// hash of what was asked in a part that nobody may pass over.
fn is_right(proof: &str, name: &str, account: &str) {
    let mut certificates = CertificateDer::pem_slice_iter(proof.as_bytes());
    let der = certificates.next().unwrap().unwrap();
    assert!(certificates.next().is_none());
    assert!(has(&der, &named(name)), "the proof is for another name");
    let hash: [u8; 32] = Sha256::digest(format!("{TOKEN}.{account}")).into();
    let kind = [
        0x06, 0x08, 0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x01, 0x1f, 0x01, 0x01, 0xff, 0x04, 0x22,
        0x04, 0x20,
    ];
    let part = [&kind[..], &hash[..]].concat();
    assert!(has(&der, &part), "the proof has another number");
}

/// Waits until something is so, for far longer than it takes.
pub fn until(what: &str, mut is_so: impl FnMut() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "it does not happen: {what}"
        );
        thread::sleep(Duration::from_millis(5));
    }
}
