//! The sound of calls: what phones agree on, and the packets between them.
//!
//! `Sound` takes packets and orders, and gives packets and events. It has no sockets, no clock and
//! no threads. `crates/engine` gives it those.

use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use types::{Net, Now, Random, SoundEvent, SoundOrder};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The address that desk phones send their sound to.
    pub office: IpAddr,
    /// Where desk phones may be.
    pub local: Vec<Net>,
    /// The even ones. The port after each of them is for its reports (RTCP).
    pub ports: Vec<u16>,
}

/// What came of one call to `Sound`. The caller empties it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Out {
    /// The port to send from, where to, and what.
    pub packets: Vec<(u16, SocketAddr, Vec<u8>)>,
    pub events: Vec<SoundEvent>,
}

pub struct Sound {}

impl Sound {
    pub fn new(_settings: Settings, _random: Box<dyn Random>) -> Self {
        Self {}
    }

    /// `port` is ours. The packet is changed in place.
    pub fn received(
        &mut self,
        _now: Now,
        _port: u16,
        _from: SocketAddr,
        _packet: &mut [u8],
        _out: &mut Out,
    ) {
    }

    pub fn order(&mut self, _now: Now, _order: SoundOrder, _out: &mut Out) {}

    pub fn due(&mut self, _now: Now, _out: &mut Out) {}

    /// When to call `due`, counted from the start.
    pub fn next_due(&self) -> Option<Duration> {
        None
    }
}
