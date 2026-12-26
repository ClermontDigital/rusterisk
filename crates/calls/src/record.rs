//! What the journal is told about a call.

use std::time::Duration;

use link::{Entry, Party, Tried};
use types::{Caller, Cause, Dialled, ExtensionId, OfficeId, RecordId, Timestamp, TrunkId, Where};

pub use crowd::{Crowd, Whose, Written};

mod crowd;

/// An entry about a call for help from before the start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Earlier {
    pub at: Timestamp,
    pub entry: Entry,
    /// Whether signalling says that its device is at home at its address.
    pub is_at_home: bool,
}

/// Apart from the call, so that it can still be written down when the call has broken.
#[derive(Debug, Clone, Copy)]
pub struct Record {
    /// What the exchange knows the call by.
    pub n: u64,
    /// What everyone else knows it by.
    pub id: RecordId,
    /// Those have a journal of their own, and what is in there was written at the beginning.
    pub is_for_help: bool,
    /// A sound check is not: nobody has called anybody.
    is_written: bool,
    began: Duration,
    /// Since when nobody is called any more, because the engine itself has taken the call.
    rang_until: Option<Duration>,
    answered: Option<Duration>,
}

impl Record {
    pub fn new(n: u64, id: RecordId, began: Duration) -> Self {
        Self {
            n,
            id,
            is_for_help: false,
            is_written: true,
            began,
            rang_until: None,
            answered: None,
        }
    }

    /// Of a call to emergency services.
    pub fn of_help(n: u64, id: RecordId, began: Duration) -> Self {
        Self {
            is_for_help: true,
            ..Self::new(n, id, began)
        }
    }

    /// Of a sound check, of which the journal hears nothing.
    pub fn unwritten(self) -> Self {
        Self {
            is_written: false,
            ..self
        }
    }

    pub fn began(&self, from: Party, dialled: Dialled) -> Entry {
        Entry::Began {
            record: self.id,
            from,
            dialled,
        }
    }

    pub fn rings(&self, extensions: Vec<ExtensionId>) -> Entry {
        Entry::Rings {
            record: self.id,
            extensions,
        }
    }

    /// `instead_of`: who has transferred the call. The time of the first answer stays.
    pub fn answered(&mut self, now: Duration, by: Party, instead_of: Option<Party>) -> Entry {
        self.answered.get_or_insert(now);
        Entry::Answered {
            record: self.id,
            by,
            instead_of,
        }
    }

    /// The two calls of whoever has transferred are one now, and this one goes on.
    pub fn joined(&self, other: &Self) -> Entry {
        Entry::Joined {
            record: other.id,
            into: self.id,
        }
    }

    pub fn stops_ringing(&mut self, now: Duration) {
        self.rang_until = Some(now);
    }

    /// Whoever speaks to nobody has not talked.
    pub fn ended(&self, now: Duration, why: Cause) -> Option<Entry> {
        let rang_until = self.answered.or(self.rang_until).unwrap_or(now);
        (!self.is_for_help && self.is_written).then(|| Entry::Ended {
            record: self.id,
            rang: seconds(self.began, rang_until),
            talked: self.answered.map_or(0, |since| seconds(since, now)),
            why,
        })
    }

    /// Why the call ends when something of ours has broken. A phone that has called for help hears
    /// the same as when there is no line, or it would send us nothing for a while.
    pub fn broken(&self) -> Cause {
        if self.is_for_help {
            Cause::NoTrunk
        } else {
            Cause::Broken
        }
    }
}

/// One thing to write down about a call for help: that no line could take it, that it is tried on a
/// line, or that somebody has answered there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attempt {
    /// When the exchange heard of it, counted from the start.
    pub heard: Duration,
    pub record: RecordId,
    pub by: Caller,
    pub address: Where,
    pub dialled: Dialled,
    pub office: Option<OfficeId>,
    pub tried: Option<Tried>,
    pub connected: bool,
    pub left_out: LeftOut,
}

/// Earlier calls that this entry speaks for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LeftOut {
    /// Those that have no entry, and how many of them had reached a line.
    pub calls: u32,
    pub tried: u32,
    /// Those that were answered, and have no entry that says so. They can have one for their line.
    pub connected: u32,
}

impl LeftOut {
    fn add(&mut self, others: Self) {
        self.calls = self.calls.saturating_add(others.calls);
        self.tried = self.tried.saturating_add(others.tried);
        self.connected = self.connected.saturating_add(others.connected);
    }
}

impl Attempt {
    /// No line has been tried.
    pub fn new(
        now: Duration,
        record: RecordId,
        by: Caller,
        address: Where,
        dialled: Dialled,
    ) -> Self {
        Self {
            heard: now,
            record,
            by,
            address,
            dialled,
            office: None,
            tried: None,
            connected: false,
            left_out: LeftOut::default(),
        }
    }

    /// Whether this entry says what is new here.
    pub fn is_in(&self, entry: &Entry) -> bool {
        match entry {
            Entry::Emergency {
                record,
                tried,
                connected,
                ..
            } => (*record, tried, *connected) == (self.record, &self.tried, self.connected),
            _ => false,
        }
    }

    fn line(&self) -> Option<TrunkId> {
        self.tried.as_ref().map(|tried| tried.trunk)
    }

    /// It is written down now.
    pub fn entry(self, now: Duration) -> Entry {
        Entry::Emergency {
            record: self.record,
            by: self.by,
            address: self.address,
            dialled: self.dialled,
            office: self.office,
            tried: self.tried,
            connected: self.connected,
            more: self.left_out.calls,
            more_tried: self.left_out.tried,
            more_connected: self.left_out.connected,
            waited: seconds(self.heard, now),
        }
    }
}

fn seconds(from: Duration, to: Duration) -> u32 {
    u32::try_from(to.saturating_sub(from).as_secs()).unwrap_or(u32::MAX)
}
