//! What the journal is told about a call.

use std::time::Duration;

use link::Entry;
use types::{Caller, Cause, DeviceId, Dialled};

/// Apart from the call, so that it can still be written down when the call has broken.
#[derive(Debug)]
pub struct Record {
    pub n: u64,
    pub from: Caller,
    pub dialled: Dialled,
    began: Duration,
    /// Who has answered, and when.
    pub answered: Option<(DeviceId, Duration)>,
}

impl Record {
    pub fn new(n: u64, from: Caller, dialled: Dialled, began: Duration) -> Self {
        Self {
            n,
            from,
            dialled,
            began,
            answered: None,
        }
    }

    pub fn began(&self) -> Entry {
        Entry::Began {
            n: self.n,
            from: self.from.clone(),
            dialled: self.dialled.clone(),
        }
    }

    pub fn ended(&self, now: Duration, why: Cause) -> Entry {
        let (answered_by, rang_until) = match &self.answered {
            Some((device, at)) => (Some(device.clone()), *at),
            None => (None, now),
        };
        Entry::Call {
            n: self.n,
            from: self.from.clone(),
            dialled: self.dialled.clone(),
            answered_by,
            rang: seconds(self.began, rang_until),
            talked: seconds(rang_until, now),
            why,
        }
    }
}

fn seconds(from: Duration, to: Duration) -> u32 {
    u32::try_from(to.saturating_sub(from).as_secs()).unwrap_or(u32::MAX)
}
