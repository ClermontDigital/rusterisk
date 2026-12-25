//! What the journal says about each use of a line, also of one for help: who was at the other end,
//! which of our numbers it was about, how long they talked, and why it ended.
//!
//! One call can use several lines, one after the other or two at once. So each use has a name of its
//! own, and what a provider puts on its bill can be compared with this.

use std::{collections::BTreeMap, net::IpAddr, time::Duration};

use link::{Entry, Way};
use types::{Cause, Dialled, ExtensionId, FullNumber, LegId, RecordId, Timestamp, TrunkId, UseId};

/// The uses that go on.
#[derive(Debug, Default)]
pub struct Uses(BTreeMap<LegId, Use>);

#[derive(Debug)]
struct Use {
    id: UseId,
    extension: Option<ExtensionId>,
    answered: Option<(Duration, Timestamp)>,
    has_heard: bool,
    code: Option<u16>,
    unlisted: Option<IpAddr>,
}

/// How a use begins.
#[derive(Debug)]
pub struct Begins {
    pub leg: LegId,
    pub record: RecordId,
    pub trunk: TrunkId,
    pub way: Way,
    /// Who is at the other end. `None`: they hide it.
    pub outside: Option<Dialled>,
    /// What we show, or what was called.
    pub ours: FullNumber,
    /// Whose minutes these are.
    pub extension: Option<ExtensionId>,
    pub is_for_help: bool,
}

impl Uses {
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn knows(&self, leg: LegId) -> bool {
        self.0.contains_key(&leg)
    }

    pub fn begins(&mut self, id: UseId, it: Begins) -> Entry {
        let new = Use {
            id,
            extension: it.extension,
            answered: None,
            has_heard: false,
            code: None,
            unlisted: None,
        };
        self.0.insert(it.leg, new);
        Entry::LineBegan {
            id,
            record: it.record,
            trunk: it.trunk,
            way: it.way,
            outside: it.outside,
            ours: it.ours,
            extension: it.extension,
            emergency: it.is_for_help,
        }
    }

    /// Somebody there has answered, or we have.
    pub fn answered(&mut self, leg: LegId, now: Duration, wall: Timestamp) {
        if let Some(it) = self.0.get_mut(&leg) {
            it.answered.get_or_insert((now, wall));
        }
    }

    /// The provider says no with this code. 0: it has said nothing at all.
    pub fn refused(&mut self, leg: LegId, code: u16) {
        if let Some(it) = self.0.get_mut(&leg) {
            it.code = Some(code).filter(|code| *code != 0);
        }
    }

    pub fn has_heard(&mut self, leg: LegId) {
        if let Some(it) = self.0.get_mut(&leg) {
            it.has_heard = true;
        }
    }

    /// The line wants its sound at an address that is not in its networks.
    pub fn is_unlisted(&mut self, leg: LegId, address: IpAddr) {
        if let Some(it) = self.0.get_mut(&leg) {
            it.unlisted = Some(address);
        }
    }

    /// `None`: this leg is not on a line.
    pub fn ends(&mut self, leg: LegId, now: Duration, why: Cause) -> Option<Entry> {
        let it = self.0.remove(&leg)?;
        let talked = it.answered.map(|(since, _)| now.saturating_sub(since));
        let seconds = talked.map_or(0, |talked| talked.as_secs());
        Some(Entry::LineEnded {
            id: it.id,
            extension: it.extension,
            answered: it.answered.map(|(_, wall)| wall),
            seconds: u32::try_from(seconds).unwrap_or(u32::MAX),
            heard: it.has_heard,
            why,
            code: it.code,
            unlisted: it.unlisted,
        })
    }
}
