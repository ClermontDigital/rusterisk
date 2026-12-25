//! What the tests of several threads need.

use std::{
    io::{self, ErrorKind, Read, Write},
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    ops::RangeInclusive,
    os::unix::net::UnixStream,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use link::{Entry, Event, Order, PhoneStatus, Reader, Site, Store};
use sip::Sip;
use tracing::Level;
use types::{
    DeviceId, DigestSum, JournalId, Lane, LegId, Maker, RecordId, Registration, Repeatable,
    SipDigest, Timestamp, Where,
};
use webs::Got;

use crate::{
    disk::Disk,
    journal::{Book, Each, Journal, Past},
    kept::Chosen,
    sound::Ports,
};

mod claims;

pub const HERE: Ipv4Addr = Ipv4Addr::LOCALHOST;
/// Far longer than anything here takes. Reached only when a test fails.
pub const LONG: Duration = Duration::from_secs(10);
/// The version, and a program that there is not.
pub const RELEASE: &str = concat!(env!("CARGO_PKG_VERSION"), " 3f9c0a17b2de");
pub const LANES: [Lane; 2] = [Lane::Ordinary, Lane::Emergency];

/// What happened, in order. The stand-ins write it and the test reads it.
pub struct Diary<T>(pub Arc<Mutex<Vec<T>>>);

impl<T> Clone for Diary<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T> Default for Diary<T> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

impl<T> Diary<T> {
    pub fn add(&self, entry: T) {
        self.0.lock().unwrap().push(entry);
    }

    pub fn take(&self) -> Vec<T> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

/// What this says in the log, on this thread.
pub fn log_of(run: impl FnOnce()) -> String {
    log_with(Level::INFO, run)
}

/// What is said on this level and on those above it.
pub fn log_with(level: Level, run: impl FnOnce()) -> String {
    #[derive(Clone, Default)]
    struct Lines(Arc<Mutex<Vec<u8>>>);

    impl Write for Lines {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let log = || {
        tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(level)
    };
    // While there is only one log, `tracing` asks the thread that comes to a line first whether
    // anybody reads it. In a test without a log that is a no, and it counts for good and for all.
    let nobody = log().with_writer(io::sink).finish();
    let _ = tracing::subscriber::set_global_default(nobody);
    let lines = Lines::default();
    let writer = lines.clone();
    let log = log().with_writer(move || writer.clone()).finish();
    tracing::subscriber::with_default(log, run);
    let lines = lines.0.lock().unwrap();
    String::from_utf8(lines.clone()).unwrap()
}

pub fn leg(lane: Lane, n: u64) -> LegId {
    let maker = Maker::Signalling;
    LegId { maker, lane, n }
}

pub fn record() -> RecordId {
    RecordId::generate(&mut Repeatable::new(5))
}

pub fn signed_in(device: DeviceId) -> PhoneStatus {
    PhoneStatus {
        device,
        address: Where::Direct(HERE.into()),
        also_at: None,
        since: Timestamp::UNIX_EPOCH,
        model: None,
        replies: None,
    }
}

/// One that nobody writes down.
pub fn journal(disk: &Disk) -> Journal {
    let random = Box::new(Repeatable::new(5));
    let book = Book::new(Some(Past::default()), random, Timestamp::UNIX_EPOCH);
    Journal::new(book, disk.clone())
}

/// Two phones, a trunk and a route for 000.
pub fn site() -> Site {
    serde_json::from_str(include_str!("../../link/testdata/site.json")).unwrap()
}

/// Where the desk phone of that site was, signed in with its password.
pub fn desk_phone_was_here() -> Registration {
    let digest = SipDigest::parse("4448482b460c0d39e4aeb9cf9c69898a").unwrap();
    Registration {
        device: DeviceId::parse("d3f9c2a81b7e4d605").unwrap(),
        contact: "sip:phone@192.168.1.5".into(),
        address: ([192, 168, 1, 5], 5060).into(),
        seconds_left: 60,
        signed_with: Some(DigestSum::of(&digest)),
    }
}

/// The real signalling, with 192.168.1.0/24 as the local network.
pub fn new_sip(site: Arc<Site>) -> Sip {
    let settings = sip::Settings {
        office: SocketAddr::from((HERE, 5060)),
        public: None,
        local: vec!["192.168.1.0/24".parse().unwrap()],
        emergency_without_sign_in: true,
        signs_in: true,
    };
    Sip::new(settings, site, Box::new(Repeatable::new(1)))
}

/// As it is when it has just come from the server.
pub fn sent(site: Arc<Site>) -> Chosen {
    Chosen::new(site).unwrap()
}

pub fn phone() -> (UdpSocket, SocketAddr) {
    let socket = UdpSocket::bind((HERE, 0)).unwrap();
    socket.set_read_timeout(Some(LONG)).unwrap();
    let address = socket.local_addr().unwrap();
    (socket, address)
}

/// The next message, with its sender.
pub fn hear(socket: &UdpSocket) -> (Vec<u8>, SocketAddr) {
    let mut bytes = [0; 10_000];
    let (length, from) = socket.recv_from(&mut bytes).unwrap();
    (bytes[..length].into(), from)
}

/// Ports that nobody else on this machine is given, also once the test has closed them and before it
/// opens them again. The first one is even.
pub fn free_ports(count: u16) -> (Ports, RangeInclusive<u16>) {
    loop {
        // One more for the sound of apps.
        let first = claims::claim(count + 1);
        let ports = first..=first + (count - 1);
        if let Ok(open) = Ports::open(HERE, ports.clone(), first + count) {
            return (open, ports);
        }
    }
}

/// Whoever runs these tests, as the kernel sees it.
pub fn own_user() -> u32 {
    rustix::process::geteuid().as_raw()
}

/// The other end of the socket.
pub struct Server {
    stream: UnixStream,
    reader: Reader<Event>,
}

impl Server {
    /// Waits until the engine has opened its socket.
    pub fn connect(path: &Path) -> Self {
        let start = Instant::now();
        loop {
            match UnixStream::connect(path) {
                Ok(stream) => {
                    stream.set_read_timeout(Some(LONG)).unwrap();
                    let reader = Reader::new();
                    return Self { stream, reader };
                }
                Err(error) => assert!(start.elapsed() < LONG, "{error}"),
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn write(&mut self, bytes: &[u8]) {
        self.stream.write_all(bytes).unwrap();
    }

    pub fn say(&mut self, order: &Order) {
        self.write(&link::write(order).unwrap());
    }

    pub fn say_json(&mut self, json: &serde_json::Value) {
        let json = json.to_string();
        self.write(&u32::try_from(json.len()).unwrap().to_be_bytes());
        self.write(json.as_bytes());
    }

    pub fn greet(&mut self) {
        self.greet_with(None, &Each::default());
    }

    /// Says which journal it knows, and what it has of it.
    pub fn greet_with(&mut self, journal: Option<JournalId>, seen: &Each<u64>) {
        self.say(&Order::Hello {
            protocol: link::PROTOCOL,
            journal,
            calls_seen: seen.calls,
            emergency_seen: seen.emergency,
            lines_seen: seen.lines,
        });
    }

    /// The next event, whatever it is. `None`: the engine has closed the connection.
    pub fn next(&mut self) -> Option<Event> {
        loop {
            if let Some(event) = self.reader.next().unwrap() {
                return Some(event.unwrap());
            }
            let mut bytes = [0; 4096];
            match self.stream.read(&mut bytes) {
                Ok(0) => return None,
                Ok(length) => self.reader.add(&bytes[..length]),
                // How Linux says that something was not read before the end.
                Err(error) if error.kind() == ErrorKind::ConnectionReset => return None,
                Err(error) => panic!("{error}"),
            }
        }
    }

    /// The next one that is more than a sign of life, and not for the journal.
    pub fn hear(&mut self) -> Option<Event> {
        let start = Instant::now();
        loop {
            let event = self.next();
            if !matches!(event, Some(Event::Alive | Event::Journal { .. })) {
                return event;
            }
            assert!(start.elapsed() < LONG, "it only says that it is alive");
        }
    }

    /// The next entry of the journal.
    pub fn entry(&mut self) -> Option<(Store, u64, Entry)> {
        let start = Instant::now();
        loop {
            assert!(start.elapsed() < LONG, "it only says that it is alive");
            match self.next()? {
                Event::Journal {
                    store, seq, entry, ..
                } => return Some((store, seq, entry)),
                other => assert_eq!(other, Event::Alive),
            }
        }
    }

    /// Takes so many bytes, whatever they are.
    pub fn read(&mut self, length: usize) {
        self.stream.read_exact(&mut vec![0; length]).unwrap();
    }

    /// Everything for the journal that comes within a moment, and nothing else but signs of life.
    pub fn entries(&mut self) -> Vec<(Store, u64, Entry)> {
        let short = Duration::from_millis(100);
        self.stream.set_read_timeout(Some(short)).unwrap();
        let mut entries = Vec::new();
        loop {
            while let Some(event) = self.reader.next().unwrap() {
                match event.unwrap() {
                    Event::Journal {
                        store, seq, entry, ..
                    } => entries.push((store, seq, entry)),
                    other => assert_eq!(other, Event::Alive),
                }
            }
            let mut bytes = [0; 4096];
            match self.stream.read(&mut bytes) {
                Ok(length) => {
                    assert!(length > 0, "the engine has closed the connection");
                    self.reader.add(&bytes[..length]);
                }
                Err(error) => {
                    let kind = error.kind();
                    let is_quiet = [ErrorKind::WouldBlock, ErrorKind::TimedOut].contains(&kind);
                    assert!(is_quiet, "{error}");
                    break;
                }
            }
        }
        self.stream.set_read_timeout(Some(LONG)).unwrap();
        entries
    }
}

/// An app or a page, as the front passes it on.
pub struct Far {
    stream: UnixStream,
    unread: Vec<u8>,
}

impl Far {
    /// Shows this of itself, once the engine has opened its socket.
    pub fn knocks(path: &Path, shows: &str) -> Self {
        Self::says_at_once(path, &format!("1 192.0.2.1 50000 1.3 {shows}\n"))
    }

    pub fn says_at_once(path: &Path, line: &str) -> Self {
        let start = Instant::now();
        let mut stream = loop {
            match UnixStream::connect(path) {
                Ok(stream) => break stream,
                Err(error) => assert!(start.elapsed() < LONG, "{error}"),
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        stream.set_read_timeout(Some(LONG)).unwrap();
        stream.write_all(line.as_bytes()).unwrap();
        let unread = Vec::new();
        Self { stream, unread }
    }

    /// What the engine says to it, without the line feed. Empty: it has closed the connection.
    pub fn answer(&mut self) -> String {
        loop {
            if let Some(end) = self.unread.iter().position(|byte| *byte == b'\n') {
                let line = self.unread.drain(..=end).take(end).collect();
                return String::from_utf8(line).unwrap();
            }
            if !self.read() {
                return String::new();
            }
        }
    }

    pub fn says(&mut self, frame: &[u8]) {
        self.stream.write_all(frame).unwrap();
    }

    pub fn message(&mut self, text: &str) {
        self.says(&webs::browser::message(text, [1, 2, 3, 4]));
    }

    /// `None`: the connection has ended.
    pub fn hears(&mut self) -> Option<Got> {
        loop {
            if let Some((got, rest)) = webs::browser::read(&self.unread) {
                self.unread = rest.to_vec();
                return Some(got);
            }
            if !self.read() {
                return None;
            }
        }
    }

    fn read(&mut self) -> bool {
        let mut bytes = [0; 4096];
        match self.stream.read(&mut bytes) {
            Ok(0) => false,
            Ok(length) => {
                self.unread.extend(&bytes[..length]);
                true
            }
            Err(error) if error.kind() == ErrorKind::ConnectionReset => false,
            Err(error) => panic!("{error}"),
        }
    }
}
