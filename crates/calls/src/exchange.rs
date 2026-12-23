use std::{sync::Arc, time::Duration};

use link::{Entry, Event, Site, Store};
use types::{Now, Random, SignalEvent, SignalOrder, SoundEvent, SoundOrder, Timestamp, limits};

/// What is the same for every site. Tests make both shorter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// How long an extension rings.
    pub ring: Duration,
    pub longest_call: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ring: Duration::from_secs(30),
            longest_call: limits::LONGEST_CALL,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// The time that `next_due` gave has come.
    Due,
    Signal(SignalEvent),
    Sound(SoundEvent),
    /// A site that has passed `link::check`.
    Site(Arc<Site>),
    ServerHere(bool),
    /// Calls to emergency services from before a restart, so that calls back find their way.
    Attempts(Vec<(Timestamp, Entry)>),
    Drain(bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    Signal(SignalOrder),
    Sound(SoundOrder),
    Journal(Store, Entry),
    Tell(Event),
}

pub struct Exchange {}

impl Exchange {
    pub fn new(_settings: Settings, _site: Arc<Site>, _random: Box<dyn Random>) -> Self {
        Self {}
    }

    pub fn handle(&mut self, _now: Now, _input: Input, _out: &mut Vec<Output>) {}

    /// When to call `handle` with `Due`, counted from the start.
    pub fn next_due(&self) -> Option<Duration> {
        None
    }
}
