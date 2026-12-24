//! What the tests of several threads need.

use std::{
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    ops::RangeInclusive,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU16, Ordering},
    },
    time::Duration,
};

use types::{Lane, LegId, Maker};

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
