//! What the journal is told about a call.

use std::time::Duration;

use link::{Entry, Party};
use types::{Caller, Cause, Dialled, ExtensionId, RecordId};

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

fn seconds(from: Duration, to: Duration) -> u32 {
    u32::try_from(to.saturating_sub(from).as_secs()).unwrap_or(u32::MAX)
}
