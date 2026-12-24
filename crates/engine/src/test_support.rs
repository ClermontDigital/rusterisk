//! What the tests of several threads need.

use std::{
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    ops::RangeInclusive,
    os::unix::net::UnixStream,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU16, Ordering},
    },
    time::{Duration, Instant},
};

use link::{Event, Order, PhoneStatus, Reader, Site};
use types::{DeviceId, Lane, LegId, Maker, RecordId, Repeatable, Timestamp};

use crate::sound::Ports;

pub const HERE: Ipv4Addr = Ipv4Addr::LOCALHOST;
/// Far longer than anything here takes. Reached only when a test fails.
pub const LONG: Duration = Duration::from_secs(10);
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
        address: HERE.into(),
        since: Timestamp::UNIX_EPOCH,
        encrypted: false,
        model: None,
        replies: None,
    }
}

/// Two phones, a trunk and a route for 000.
pub fn site() -> Site {
    serde_json::from_str(include_str!("../../link/testdata/site.json")).unwrap()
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

/// Ports for sound that nobody else on this machine has. The first one is even.
pub fn free_ports(count: u16) -> (Ports, RangeInclusive<u16>) {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let start = u16::try_from(std::process::id() % 1000).unwrap() * 20;
    for _ in 0..1000 {
        let step = NEXT.fetch_add(count.next_multiple_of(2), Ordering::SeqCst);
        let first = 20_000 + (start + step) % 40_000;
        let ports = first..=first + (count - 1);
        if let Ok(open) = Ports::open(HERE, ports.clone()) {
            return (open, ports);
        }
    }
    panic!("no free ports");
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
        self.say(&Order::Hello {
            protocol: link::PROTOCOL,
            journal: None,
            calls_seen: 0,
            emergency_seen: 0,
            lines_seen: 0,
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

    /// The next one that is more than a sign of life.
    pub fn hear(&mut self) -> Option<Event> {
        loop {
            let event = self.next();
            if event != Some(Event::Alive) {
                return event;
            }
        }
    }

    pub fn hears_nothing(&mut self) {
        let short = Duration::from_millis(100);
        self.stream.set_read_timeout(Some(short)).unwrap();
        let error = self.stream.read(&mut [0]).unwrap_err();
        assert!(
            matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
            "{error}"
        );
        self.stream.set_read_timeout(Some(LONG)).unwrap();
    }
}
