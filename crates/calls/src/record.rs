//! What the journal is told about a call.

use std::{net::IpAddr, time::Duration};

use link::{Entry, Party};
use types::{Caller, Cause, Dialled, ExtensionId, OfficeId, RecordId};

/// Apart from the call, so that it can still be written down when the call has broken.
#[derive(Debug)]
pub struct Record {
    /// What the exchange knows the call by.
    pub n: u64,
    /// What everyone else knows it by.
    pub id: RecordId,
    pub from: Caller,
    began: Duration,
    answered: Option<Duration>,
}

impl Record {
    pub fn new(n: u64, id: RecordId, from: Caller, began: Duration) -> Self {
        Self {
            n,
            id,
            from,
            began,
            answered: None,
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

    pub fn answered(&mut self, now: Duration, by: Party) -> Entry {
        self.answered = Some(now);
        Entry::Answered {
            record: self.id,
            by,
            // Nothing can be transferred yet.
            instead_of: None,
        }
    }

    pub fn ended(&self, now: Duration, why: Cause) -> Entry {
        let rang_until = self.answered.unwrap_or(now);
        Entry::Ended {
            record: self.id,
            rang: seconds(self.began, rang_until),
            talked: seconds(rang_until, now),
            why,
        }
    }
}

/// Somebody has called for help.
#[derive(Debug)]
pub struct Attempt {
    pub record: RecordId,
    pub by: Caller,
    pub address: IpAddr,
    pub dialled: Dialled,
    /// How many calls this stands for, with the one that it describes.
    pub count: u32,
}

impl Attempt {
    /// No line has taken it.
    pub fn entry(self, office: Option<OfficeId>) -> Entry {
        Entry::Emergency {
            record: self.record,
            by: self.by,
            address: self.address,
            dialled: self.dialled,
            office,
            tried: None,
            connected: false,
            more: self.count.saturating_sub(1),
            more_tried: 0,
        }
    }
}

fn seconds(from: Duration, to: Duration) -> u32 {
    u32::try_from(to.saturating_sub(from).as_secs()).unwrap_or(u32::MAX)
}
