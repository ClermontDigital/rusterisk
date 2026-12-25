//! Starts the front, stands behind it as the engine or the server would, and connects to it as
//! phones and browsers do. Each file of tests uses a part of this.

#![allow(dead_code, clippy::indexing_slicing, clippy::unwrap_used)]

pub mod image;
pub mod made;

use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpStream},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use preface::{
    Preface,
    app::{self, Answer, Who},
    problem::Problems,
};
use rustix::{
    net::{AddressFamily, SocketFlags, SocketType, bind, connect, socket_with, sockopt},
    process::{Pid, Resource, Rlimit, Signal, getrlimit, kill_process, setrlimit},
};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, RootCertStore, SignatureScheme,
    StreamOwned, SupportedProtocolVersion,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{
        CryptoProvider,
        aws_lc_rs::{default_provider, kx_group},
    },
    pki_types::{CertificateDer, ServerName, UnixTime, pem::PemObject},
    version::{TLS12, TLS13},
};
use tempfile::TempDir;

use self::made::{Authority, Made};

/// Names the program that these tests start, in place of the one that Cargo has built beside
/// them. The job that has built the image names the program as it is in there, because that
/// one is built for another C library and with other settings.
pub const UNDER_TEST: &str = "RUSTERISK_FRONT_UNDER_TEST";
/// Far longer than anything here takes. Reached only when a test fails.
pub const LONG: Duration = Duration::from_secs(10);
/// The name of the site, which is the name of its pages.
pub const NAME: &str = "pbx.example";
/// The name that its desk phones connect to.
pub const PHONES_NAME: &str = "phones.pbx.example";
/// What pages are spoken in.
pub const PAGES: &[u8] = b"http/1.1";
/// What an authority names when it asks for a proof.
pub const PROOF: &[u8] = b"acme-tls/1";

/// The second since 1970 that it is now.
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// An address of this machine. Each one has its own store of handshakes at the front.
pub fn address(number: u16) -> Ipv4Addr {
    let [high, low] = number.to_be_bytes();
    Ipv4Addr::new(127, 1, high, low)
}

/// A test with hundreds of connections holds more open files than a program gets by itself.
pub fn many_files() {
    let wanted = 16_384;
    let Rlimit { current, maximum } = getrlimit(Resource::Nofile);
    if current.is_some_and(|current| current < wanted) {
        let current = Some(maximum.map_or(wanted, |maximum| maximum.min(wanted)));
        setrlimit(Resource::Nofile, Rlimit { current, maximum }).unwrap();
    }
}

/// Waits until something is so, and gives it.
pub fn until<T>(what: &str, mut is_so: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(found) = is_so() {
            return found;
        }
        assert!(start.elapsed() < LONG, "it does not happen: {what}");
        thread::sleep(Duration::from_millis(2));
    }
}

/// Bytes that are not the same from one place to the next, so that a piece that is lost or
/// comes twice is noticed.
pub fn much(bytes: usize) -> Vec<u8> {
    (0..bytes).map(|at| (at % 251) as u8).collect()
}

/// Writes until nothing more is taken, and gives how much was taken. Whoever writes has to give
/// up after a moment for this, or must not wait at all.
pub fn pour(into: &mut impl Write) -> usize {
    let piece = much(4096);
    let mut taken = 0;
    while taken < 64 * 1024 * 1024 {
        match into.write(&piece) {
            Ok(some) => taken += some,
            Err(error) => {
                let kinds = [io::ErrorKind::WouldBlock, io::ErrorKind::TimedOut];
                assert!(kinds.contains(&error.kind()), "{error}");
                break;
            }
        }
    }
    taken
}

/// What `pour` has written, as far as it goes.
pub fn poured(bytes: usize) -> Vec<u8> {
    let piece = much(4096);
    piece.iter().copied().cycle().take(bytes).collect()
}

/// The beginning of a first message that says of itself that it is nearly as long as TLS allows,
/// cut after so many bytes.
pub fn long_hello(bytes: usize) -> Vec<u8> {
    // A message of a handshake begins with its kind and its length in three bytes.
    let mut message: Vec<u8> = vec![1, 0, 0xff, 0];
    message.resize(4 + 0xff00, 0);
    // It comes in records, each with its kind, a version, and its length in two bytes.
    let mut sent: Vec<u8> = Vec::new();
    for record in message.chunks(16_384) {
        sent.extend([0x16, 0x03, 0x03]);
        sent.extend(u16::try_from(record.len()).unwrap().to_be_bytes());
        sent.extend(record);
    }
    sent.truncate(bytes);
    sent
}

/// The folders of one front, and whoever signs its certificates.
pub struct Site {
    folder: TempDir,
    pub role: &'static str,
    pub authority: Authority,
}

impl Site {
    /// Without any certificate.
    pub fn empty(role: &'static str) -> Self {
        let folder = TempDir::new().unwrap();
        fs::create_dir(folder.path().join("tls")).unwrap();
        fs::create_dir(folder.path().join("problem")).unwrap();
        Self {
            folder,
            role,
            authority: Authority::new("tests"),
        }
    }

    /// With a certificate that is good for an hour, and the root that it leads to.
    pub fn new(role: &'static str) -> Self {
        let site = Self::empty(role);
        site.put("roots.pem", &site.authority.root());
        site.put("current.pem", &site.good().file());
        site
    }

    /// The name that clients of this front ask for.
    pub fn name(&self) -> &'static str {
        match self.role {
            "phones" => PHONES_NAME,
            _ => NAME,
        }
    }

    /// A certificate for this front that counts now.
    pub fn good(&self) -> Made {
        let now = now();
        self.authority.issue(self.name(), now - 3600, now + 3600)
    }

    /// Puts a file into the folder of certificates, as the certificate program does: written
    /// under another name, and then given its own.
    pub fn put(&self, file: &str, content: &str) {
        let tls = self.folder.path().join("tls");
        fs::write(tls.join("new"), content).unwrap();
        fs::rename(tls.join("new"), tls.join(file)).unwrap();
    }

    pub fn file(&self, file: &str) -> PathBuf {
        self.folder.path().join("tls").join(file)
    }

    /// Where the engine or the server listens.
    pub fn socket(&self) -> PathBuf {
        self.folder.path().join("behind.sock")
    }

    /// Where the engine listens for apps and pages that want to be phones. Only the front for
    /// pages looks there.
    pub fn apps_socket(&self) -> PathBuf {
        self.folder.path().join("apps.sock")
    }

    /// A file in the folder in which the front writes about its certificate.
    pub fn problem_file(&self, file: &str) -> PathBuf {
        self.folder.path().join("problem").join(file)
    }

    /// What the front has written about its certificate, if it has written anything yet.
    pub fn problem(&self) -> Option<Problems> {
        let bytes = fs::read(self.folder.path().join("problem/problem")).ok()?;
        Some(preface::problem::read(&bytes).expect("the file has its form"))
    }

    /// Waits until the front has written this about its certificate.
    pub fn problem_is(&self, what: &str, is_so: impl Fn(&Problems) -> bool) -> Problems {
        until(what, || self.problem().filter(&is_so))
    }

    pub fn command(&self) -> Command {
        match std::env::var_os(UNDER_TEST) {
            Some(named) => self.command_of(Path::new(&named)),
            None => self.command_of(Path::new(env!("CARGO_BIN_EXE_rusterisk-front"))),
        }
    }

    /// Asks the front that listens there whether it is well, as Docker asks in its container.
    /// Gives the answer, and what was said with it.
    pub fn asked(&self, front: SocketAddrV4) -> (bool, String) {
        let mut command = self.command();
        command
            .arg("healthcheck")
            .env("RUSTERISK_TEST_LISTEN", front.to_string());
        ended_by_itself(&mut command)
    }

    /// The same for a program that was built elsewhere, as the one in the image is.
    pub fn command_of(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("RUSTERISK_FRONT", self.role)
            .env("RUSTERISK_NAME", NAME)
            .env("RUSTERISK_PHONES_NAME", PHONES_NAME)
            .env("RUSTERISK_TEST_LISTEN", "127.0.0.1:0")
            .env("RUSTERISK_TEST_SOCKET", self.socket())
            .env("RUSTERISK_TEST_APPS_SOCKET", self.apps_socket())
            .env("RUSTERISK_TEST_TLS", self.folder.path().join("tls"))
            .env("RUSTERISK_TEST_PROBLEM", self.folder.path().join("problem"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
}

/// The line of the log about a connection that has ended.
#[derive(Debug, Clone, PartialEq)]
pub struct Ended {
    pub peer: SocketAddrV4,
    /// `1.2`, `1.3`, or `-` if it never came that far.
    pub tls: String,
    /// In seconds.
    pub lasted: f64,
    pub word: String,
}

/// Whether this is how a line of the log begins: 2026-12-25T01:02:03Z
fn is_stamp(time: &str) -> bool {
    time.len() == 20 && time.ends_with('Z') && time.contains('T')
}

fn ended(line: &str) -> Option<Ended> {
    let mut parts = line.split(' ');
    let time = parts.next()?;
    let ours = parts.next()? == "connection";
    let ended = Ended {
        peer: parts.next()?.parse().ok()?,
        tls: parts.next()?.to_owned(),
        lasted: parts.next()?.parse().ok()?,
        word: parts.next()?.to_owned(),
    };
    (is_stamp(time) && ours && parts.next().is_none()).then_some(ended)
}

/// The lines about connections that have ended, in what a front has said.
pub fn all_ended(said: &str) -> Vec<Ended> {
    said.lines().filter_map(ended).collect()
}

/// How many lines about connections the front says it has left out, each time that it says so.
/// It says how each of them ended as well, and those numbers are the same lines.
pub fn left_out(said: &str) -> Vec<usize> {
    let counts = said.lines().filter_map(|line| {
        let (start, by_word) = line.split_once(" more lines about connections: ")?;
        let (start, count) = start.rsplit_once(' ')?;
        let (time, words) = start.split_once(' ')?;
        if !is_stamp(time) || words != "left out" {
            return None;
        }
        let count: usize = count.parse().unwrap();
        let each = by_word.split(", ").map(|one| {
            let (number, word) = one.split_once(' ').unwrap();
            assert!(!word.is_empty() && !word.contains(' '), "{line}");
            number.parse::<usize>().unwrap()
        });
        assert_eq!(each.sum::<usize>(), count, "{line}");
        Some(count)
    });
    counts.collect()
}

/// Each line of a front begins with the time and a word of ours, whatever it is about. Only
/// the queue of the log has a line of its own, for what had no room in it.
pub fn every_line_begins_as_ours(said: &str) {
    for line in said.lines() {
        if line.starts_with("Lines are missing here") {
            continue;
        }
        let (time, words) = line.split_once(' ').unwrap_or((line, ""));
        let ours = words.starts_with(|first: char| first.is_ascii_lowercase());
        assert!(
            is_stamp(time) && ours && line.is_ascii(),
            "a line that does not begin as the lines of the front do: {line:?}\n{said}"
        );
    }
}

/// The front, ready for clients.
pub struct Running {
    child: Child,
    /// Up to now.
    said: Arc<Mutex<String>>,
    readers: Vec<JoinHandle<()>>,
    /// Where it listens.
    pub at: SocketAddrV4,
}

impl Running {
    pub fn start(site: &Site) -> Self {
        Self::start_with(&mut site.command())
    }

    pub fn start_with(command: &mut Command) -> Self {
        let mut child = command.spawn().unwrap();
        let said = Arc::default();
        let readers = vec![
            keep(child.stdout.take().unwrap(), &said),
            keep(child.stderr.take().unwrap(), &said),
        ];
        let mut running = Self {
            child,
            said,
            readers,
            at: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
        };
        let ready = running.wait_for("ready as ");
        running.at = ready.rsplit(' ').next().unwrap().parse().unwrap();
        running
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn said(&self) -> String {
        self.said.lock().unwrap().clone()
    }

    /// Waits until it says this, and gives the line.
    pub fn wait_for(&mut self, it_says: &str) -> String {
        let start = Instant::now();
        loop {
            let said = self.said();
            if let Some(line) = said.lines().find(|line| line.contains(it_says)) {
                return line.to_owned();
            }
            let end = self.child.try_wait().unwrap();
            assert!(end.is_none(), "it ended before it said: {it_says}\n{said}");
            assert!(start.elapsed() < LONG, "it does not say: {it_says}\n{said}");
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// The lines about connections that have ended, up to now.
    pub fn all_ended(&self) -> Vec<Ended> {
        all_ended(&self.said())
    }

    /// The line about the connection of this client, if the front has written it.
    pub fn has_ended(&self, client: SocketAddrV4) -> Option<Ended> {
        self.all_ended()
            .into_iter()
            .find(|ended| ended.peer == client)
    }

    /// How the connection of this client ended, once the front says so.
    pub fn end_of(&self, client: SocketAddrV4) -> Ended {
        until("the front says how a connection ended", || {
            self.has_ended(client)
        })
    }

    pub fn signal(&self, signal: Signal) {
        kill_process(Pid::from_child(&self.child), signal).unwrap();
    }

    /// Asks it to end. Gives whether it ended well, and all it said.
    pub fn stop(self) -> (bool, String) {
        self.signal(Signal::TERM);
        self.end()
    }

    /// The same, for a front that ends by itself.
    pub fn end(self) -> (bool, String) {
        self.end_within(LONG)
    }

    /// The same, for a front that takes its time to end.
    pub fn end_within(mut self, patience: Duration) -> (bool, String) {
        let asked = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(asked.elapsed() < patience, "it does not end");
            thread::sleep(Duration::from_millis(1));
        };
        for reader in self.readers.drain(..) {
            reader.join().unwrap();
        }
        let said = self.said();
        every_line_begins_as_ours(&said);
        (status.success(), said)
    }
}

/// Runs a program that has to end by itself, and does not wait for it without end. Gives
/// whether it ended well, and all it said.
pub fn ended_by_itself(command: &mut Command) -> (bool, String) {
    let mut child = command.spawn().unwrap();
    let said = Arc::default();
    let readers = [
        keep(child.stdout.take().unwrap(), &said),
        keep(child.stderr.take().unwrap(), &said),
    ];
    let began = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if began.elapsed() > LONG {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(1));
    };
    for reader in readers {
        reader.join().unwrap();
    }
    let said = said.lock().unwrap().clone();
    every_line_begins_as_ours(&said);
    match status {
        Some(status) => (status.success(), said),
        None => panic!("it runs on, and should have ended by itself\n{said}"),
    }
}

/// Adds each line to `said`, until there are no more.
fn keep(from: impl Read + Send + 'static, said: &Arc<Mutex<String>>) -> JoinHandle<()> {
    let said = Arc::clone(said);
    thread::spawn(move || {
        for line in BufReader::new(from).lines() {
            let mut said = said.lock().unwrap();
            said.push_str(&line.unwrap());
            said.push('\n');
        }
    })
}

impl Drop for Running {
    /// A test that fails must not leave it behind.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
        if thread::panicking() {
            eprintln!("The front had said:\n{}", self.said());
        }
    }
}

/// Stands where the engine or the server stands: behind the front, at its socket.
pub struct Behind {
    listener: UnixListener,
}

/// A connection that the front has passed on, after its first line.
pub struct Passed {
    pub stream: UnixStream,
    /// What the first line said.
    pub first: Preface,
}

/// Somebody who wants to be a phone, as the engine gets it: after the line that says who that is,
/// and before the engine has answered.
pub struct Asks {
    stream: UnixStream,
    /// Where the client is, as the front has seen it.
    pub first: Preface,
    /// What the client shows of itself.
    pub who: Who,
}

impl Asks {
    /// The engine says this. After a yes, the connection is one that the front passes on.
    pub fn is_told(self, answer: Answer) -> Passed {
        let Self { stream, first, .. } = self;
        let mut passed = Passed { stream, first };
        passed.send(answer.line().as_bytes());
        passed
    }
}

impl Behind {
    pub fn new(site: &Site) -> Self {
        let listener = UnixListener::bind(site.socket()).unwrap();
        listener.set_nonblocking(true).unwrap();
        Self { listener }
    }

    /// Stands where the engine listens for apps and pages that want to be phones.
    pub fn for_apps(site: &Site) -> Self {
        let listener = UnixListener::bind(site.apps_socket()).unwrap();
        listener.set_nonblocking(true).unwrap();
        Self { listener }
    }

    /// The next one that the front asks about.
    pub fn next_asks(&self) -> Asks {
        let stream = self.accept(LONG).expect("the front asks the engine");
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(LONG)).unwrap();
        stream.set_write_timeout(Some(LONG)).unwrap();
        // Byte by byte, so that nothing of what the client sends later is taken with the line.
        let mut line = Vec::new();
        let visitor = loop {
            let mut byte = [0];
            (&stream).read_exact(&mut byte).unwrap();
            line.push(byte[0]);
            if let Some(visitor) = app::read(&line).unwrap() {
                break visitor;
            }
        };
        Asks {
            stream,
            first: visitor.preface,
            who: visitor.who,
        }
    }

    fn accept(&self, within: Duration) -> Option<UnixStream> {
        let start = Instant::now();
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => return Some(stream),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => panic!("nothing can be accepted behind the front: {error}"),
            }
            if start.elapsed() >= within {
                return None;
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// The next connection that the front passes on.
    pub fn next(&self) -> Passed {
        let stream = self.accept(LONG);
        Passed::new(stream.expect("the front passes a connection on"))
    }

    /// The same, for a test that measures how long the front takes. It looks again and again
    /// without a pause, so that no time passes between the arrival of the connection and the
    /// look.
    pub fn next_at_once(&self) -> Passed {
        let start = Instant::now();
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => return Passed::new(stream),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => panic!("nothing can be accepted behind the front: {error}"),
            }
            assert!(start.elapsed() < LONG, "the front passes no connection on");
            std::hint::spin_loop();
        }
    }

    /// Whether the front passes nothing on for this long.
    pub fn gets_nothing(&self, within: Duration) -> bool {
        self.accept(within).is_none()
    }

    /// Takes every connection from now on and keeps it open, as an engine with many phones.
    pub fn takes_all(self) -> Kept {
        let kept = Kept(Arc::default());
        let all = Arc::clone(&kept.0);
        thread::spawn(move || {
            while let Some(stream) = self.accept(Duration::from_secs(600)) {
                let passed = Passed::new(stream);
                all.lock().unwrap().push(passed);
            }
        });
        kept
    }
}

/// The connections that the front has passed on, kept open behind it.
pub struct Kept(Arc<Mutex<Vec<Passed>>>);

impl Kept {
    pub fn count(&self) -> usize {
        self.0.lock().unwrap().len()
    }

    /// The connection of this client, once the front has passed it on. It is not kept any more
    /// then.
    pub fn take(&self, client: SocketAddrV4) -> Passed {
        until("the front passes a connection on", || {
            let mut all = self.0.lock().unwrap();
            let at = all
                .iter()
                .position(|passed| passed.first.client == client)?;
            Some(all.swap_remove(at))
        })
    }
}

impl Passed {
    fn new(stream: UnixStream) -> Self {
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(LONG)).unwrap();
        stream.set_write_timeout(Some(LONG)).unwrap();
        // Byte by byte, so that nothing of what the client sent is taken with the line.
        let mut line = Vec::new();
        let first = loop {
            let mut byte = [0];
            (&stream).read_exact(&mut byte).unwrap();
            line.push(byte[0]);
            if let Some((first, length)) = preface::read(&line).unwrap() {
                assert_eq!(length, line.len());
                break first;
            }
        };
        Self { stream, first }
    }

    pub fn send(&mut self, bytes: &[u8]) {
        self.stream.write_all(bytes).unwrap();
    }

    pub fn receive(&mut self, count: usize) -> Vec<u8> {
        let mut bytes = vec![0; count];
        self.stream.read_exact(&mut bytes).unwrap();
        bytes
    }

    /// Whether the front takes nothing from this side any more.
    pub fn takes_nothing(&mut self) -> bool {
        self.stream.write_all(b"late").is_err()
    }

    /// Everything that still comes, until the front says that the client has ended.
    pub fn rest(&mut self) -> Vec<u8> {
        let mut bytes = Vec::new();
        self.stream.read_to_end(&mut bytes).unwrap();
        bytes
    }
}

/// Believes every certificate. Only for the client that asks for a proof, because a proof is
/// made so that no ordinary client takes it.
#[derive(Debug)]
struct Anything(Arc<CryptoProvider>);

impl ServerCertVerifier for Anything {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// A TCP connection to the front from one of the addresses of this machine. The kernel keeps so
/// much for it of what is sent to it, and of what it sends, if that is said.
pub fn tcp(from: Ipv4Addr, to: SocketAddrV4, keeps: Option<usize>) -> TcpStream {
    // Closed in every program that a test starts meanwhile, or that one would hold it open.
    let flags = SocketFlags::CLOEXEC;
    let socket = socket_with(AddressFamily::INET, SocketType::STREAM, flags, None).unwrap();
    if let Some(keeps) = keeps {
        sockopt::set_socket_recv_buffer_size(&socket, keeps).unwrap();
        sockopt::set_socket_send_buffer_size(&socket, keeps).unwrap();
    }
    bind(&socket, &SocketAddrV4::new(from, 0)).unwrap();
    connect(&socket, &to).unwrap();
    let tcp = TcpStream::from(socket);
    tcp.set_read_timeout(Some(LONG)).unwrap();
    tcp.set_write_timeout(Some(LONG)).unwrap();
    tcp
}

pub fn local(tcp: &TcpStream) -> SocketAddrV4 {
    match tcp.local_addr().unwrap() {
        SocketAddr::V4(local) => local,
        SocketAddr::V6(_) => panic!("the tests use IPv4"),
    }
}

/// Whether the front has closed a connection, without waiting for it. What the front may have
/// said before it closed is read and dropped.
pub fn is_closed(tcp: &TcpStream) -> bool {
    tcp.set_nonblocking(true).unwrap();
    let mut from = tcp;
    let mut bytes = [0; 512];
    let closed = loop {
        match from.read(&mut bytes) {
            Ok(0) => break true,
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break false,
            Err(_) => break true,
        }
    };
    tcp.set_nonblocking(false).unwrap();
    closed
}

/// What a client is like. Most tests change one thing about it.
#[derive(Clone)]
pub struct Client {
    /// The address that it comes from.
    pub from: Ipv4Addr,
    /// The name that it wants the certificate to be for.
    pub name: &'static str,
    /// Whether it asks for that name. Some desk phones ask for none.
    pub asks: bool,
    pub versions: Vec<&'static SupportedProtocolVersion>,
    pub protocols: Vec<&'static [u8]>,
    /// The roots that it knows.
    pub roots: String,
    /// It knows the curve P-256 and no other, as old desk phones do.
    pub only_the_old_curve: bool,
    /// It takes every certificate.
    pub believes_anything: bool,
    /// What the kernel keeps for it, if not what it keeps by itself.
    pub keeps: Option<usize>,
}

/// A client after its handshake, or after the attempt.
pub struct Tried {
    /// Its own address and port, which is how the front names it.
    pub local: SocketAddrV4,
    pub tls: StreamOwned<ClientConnection, TcpStream>,
    /// Why the handshake failed, if it did.
    pub failed: Option<io::Error>,
}

impl Client {
    /// A client as this front expects it.
    pub fn of(site: &Site) -> Self {
        Self {
            // Not the first address of this machine: who comes from that one is taken for the
            // question whether the front is well.
            from: address(0),
            name: site.name(),
            asks: true,
            versions: vec![&TLS13, &TLS12],
            protocols: match site.role {
                "phones" => Vec::new(),
                _ => vec![PAGES],
            },
            roots: site.authority.root(),
            only_the_old_curve: false,
            believes_anything: false,
            keeps: None,
        }
    }

    pub fn config(&self) -> Arc<ClientConfig> {
        let mut provider = default_provider();
        if self.only_the_old_curve {
            provider.kx_groups = vec![kx_group::SECP256R1];
        }
        let provider = Arc::new(provider);
        let mut roots = RootCertStore::empty();
        for root in CertificateDer::pem_slice_iter(self.roots.as_bytes()) {
            roots.add(root.unwrap()).unwrap();
        }
        let mut config = ClientConfig::builder_with_provider(Arc::clone(&provider))
            .with_protocol_versions(&self.versions)
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.enable_sni = self.asks;
        config.alpn_protocols = self.protocols.iter().map(|name| name.to_vec()).collect();
        if self.believes_anything {
            let anything = Arc::new(Anything(provider));
            config.dangerous().set_certificate_verifier(anything);
        }
        Arc::new(config)
    }

    /// Connects, and tries the handshake. What a client remembers of earlier connections is in
    /// `config`.
    pub fn try_with(&self, config: Arc<ClientConfig>, to: SocketAddrV4) -> Tried {
        let mut tcp = tcp(self.from, to, self.keeps);
        let local = local(&tcp);
        let name = ServerName::try_from(self.name).unwrap();
        let mut client = ClientConnection::new(config, name).unwrap();
        let mut failed = None;
        while client.is_handshaking() {
            if let Err(error) = client.complete_io(&mut tcp) {
                failed = Some(error);
                break;
            }
        }
        Tried {
            local,
            tls: StreamOwned::new(client, tcp),
            failed,
        }
    }

    pub fn try_connect(&self, to: SocketAddrV4) -> Tried {
        self.try_with(self.config(), to)
    }

    /// Connects, and has a handshake that ends well.
    pub fn connect(&self, to: SocketAddrV4) -> Tried {
        let tried = self.try_connect(to);
        assert!(tried.failed.is_none(), "{:?}", tried.failed);
        tried
    }
}

impl Tried {
    /// What TLS said about the failure, if it was TLS that failed.
    pub fn error(&self) -> Option<&rustls::Error> {
        let failed = self.failed.as_ref()?;
        failed.get_ref()?.downcast_ref::<rustls::Error>()
    }

    /// The certificate that the front has shown, if it has shown one.
    pub fn shown(&self) -> Option<Vec<u8>> {
        let shown = self.tls.conn.peer_certificates()?;
        Some(shown.first()?.to_vec())
    }

    pub fn send(&mut self, bytes: &[u8]) {
        self.tls.write_all(bytes).unwrap();
        self.tls.flush().unwrap();
    }

    pub fn receive(&mut self, count: usize) -> Vec<u8> {
        let mut bytes = vec![0; count];
        self.tls.read_exact(&mut bytes).unwrap();
        bytes
    }

    /// Says that it has ended, as TLS has it, and sends nothing more.
    pub fn end(&mut self) {
        self.tls.conn.send_close_notify();
        while self.tls.conn.wants_write() {
            self.tls.conn.write_tls(&mut self.tls.sock).unwrap();
        }
        // The front may have let go of the connection by now. Then nothing is left to shut,
        // and the kernel says so.
        let _ = self.tls.sock.shutdown(Shutdown::Write);
    }

    /// Everything that still comes. And whether the front said that this is the end, as TLS has
    /// it, or the connection just ended.
    pub fn rest(&mut self) -> (Vec<u8>, bool) {
        let mut bytes = Vec::new();
        match self.tls.read_to_end(&mut bytes) {
            Ok(_) => (bytes, true),
            Err(error) => {
                let kinds = [io::ErrorKind::UnexpectedEof, io::ErrorKind::ConnectionReset];
                assert!(kinds.contains(&error.kind()), "{error}");
                (bytes, false)
            }
        }
    }
}
