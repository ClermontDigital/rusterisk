//! SIP, written from the RFCs.
//!
//! `Sip` takes packets and orders, and gives packets and events. It has no sockets, no clock and no
//! threads. `crates/engine` gives it those.

use std::{net::SocketAddr, sync::Arc, time::Duration};

use link::Site;
use types::{Net, Now, Random, Registration, SignalEvent, SignalOrder};

/// How a message came, and how one gets back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Path {
    /// Socket 0 is the one for desk phones.
    Udp {
        socket: u16,
        remote: SocketAddr,
    },
    App {
        connection: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The address that phones know. It is written into messages.
    pub office: SocketAddr,
    /// Where desk phones may be.
    pub local: Vec<Net>,
    pub emergency_without_sign_in: bool,
}

/// What came of one call to `Sip`. The caller empties it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Out {
    pub packets: Vec<(Path, Vec<u8>)>,
    pub events: Vec<SignalEvent>,
    /// Connections of apps to close.
    pub close: Vec<u64>,
}

pub struct Sip {}

impl Sip {
    pub fn new(_settings: Settings, _site: Arc<Site>, _random: Box<dyn Random>) -> Self {
        Self {}
    }

    pub fn received(&mut self, _now: Now, _path: Path, _bytes: &[u8], _out: &mut Out) {}

    pub fn order(&mut self, _now: Now, _order: SignalOrder, _out: &mut Out) {}

    pub fn site(&mut self, _now: Now, _site: Arc<Site>, _out: &mut Out) {}

    /// While this is on, new ordinary calls get 503 before anything is kept of them.
    pub fn busy(&mut self, _refuse_ordinary: bool) {}

    /// Everything to keep for a restart.
    pub fn registrations(&self, _now: Now) -> Vec<Registration> {
        Vec::new()
    }

    pub fn restore(&mut self, _now: Now, _kept: Vec<Registration>, _out: &mut Out) {}

    pub fn due(&mut self, _now: Now, _out: &mut Out) {}

    /// When to call `due`, counted from the start.
    pub fn next_due(&self) -> Option<Duration> {
        None
    }
}
