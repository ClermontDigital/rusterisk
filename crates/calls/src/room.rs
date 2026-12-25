//! Room that was made for calls to emergency services on lines that were full.
//!
//! An ordinary call has ended for it. So that this was not for nothing, the place stays closed to
//! ordinary calls until some time after the call for help is over, and the next one for help takes
//! it and ends nobody's.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use types::{
    TrunkId,
    limits::{ROOM_AFTER_LAST_CALL, ROOM_GUESSED_EVERY, ROOM_KEPT, STRANGER_DISPLACES_EVERY},
};

/// There is a new place only if no other one is free on that line. So a line never has more than
/// there were calls for help at the same time.
#[derive(Debug, Default)]
pub struct Rooms {
    places: Vec<Kept>,
    /// When a call has ended on a line that was free by our count.
    guessed: BTreeMap<TrunkId, Duration>,
    /// When one has ended for somebody who has not signed in, on any line.
    for_strangers: Option<Duration>,
    /// When we have ended a call there for the last time, for whatever reason.
    ended: BTreeMap<TrunkId, Duration>,
}

#[derive(Debug)]
struct Kept {
    trunk: TrunkId,
    /// How many calls were on that line when it had no room. The provider can allow fewer than the
    /// site says.
    most: usize,
    until: Until,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Until {
    /// This call for help has it.
    Over(u64),
    Time(Duration),
}

impl Kept {
    fn is_free(&self, now: Duration) -> bool {
        matches!(self.until, Until::Time(until) if until > now)
    }
}

impl Rooms {
    /// Whether an ordinary call there can end for one for help.
    pub fn can_make(&self, now: Duration, trunk: TrunkId, is_full: bool, is_signed: bool) -> bool {
        let is_past = |last: Option<Duration>, time: Duration| {
            last.is_none_or(|last| last.saturating_add(time) <= now)
        };
        match (is_full, is_signed) {
            (true, true) => true,
            (true, false) => is_past(self.for_strangers, STRANGER_DISPLACES_EVERY),
            (false, true) => is_past(self.guessed.get(&trunk).copied(), ROOM_GUESSED_EVERY),
            (false, false) => false,
        }
    }

    /// One has ended for that.
    pub fn made(&mut self, now: Duration, trunk: TrunkId, is_full: bool, is_signed: bool) {
        if !is_full {
            self.guessed.insert(trunk, now);
        }
        if !is_signed {
            self.for_strangers = Some(now);
        }
    }

    /// The call for help with this number is tried on this line. `made`: a call has ended there for
    /// it, and before that there were so many. This is a new place, unless there is one already.
    pub fn takes(&mut self, now: Duration, trunk: TrunkId, n: u64, made: Option<usize>) {
        self.places
            .retain(|it| it.is_free(now) || matches!(it.until, Until::Over(_)));
        let mut here = self.places.iter_mut().filter(|it| it.trunk == trunk);
        let until = Until::Over(n);
        if here.any(|it| it.until == until) {
            return;
        }
        let mut here = self.places.iter_mut().filter(|it| it.trunk == trunk);
        if let Some(it) = here.find(|it| it.is_free(now)) {
            it.until = until;
        } else if let Some(most) = made {
            self.places.push(Kept { trunk, most, until });
        }
    }

    /// We have ended a call on this line.
    pub fn has_ended(&mut self, now: Duration, trunk: TrunkId) {
        self.ended.insert(trunk, now);
    }

    /// Whether the provider may still count a call that we have ended.
    pub fn has_just_ended(&self, now: Duration, trunk: TrunkId) -> bool {
        let ended = self.ended.get(&trunk);
        ended.is_some_and(|at| now < at.saturating_add(ROOM_AFTER_LAST_CALL))
    }

    /// This call for help is over.
    pub fn over(&mut self, now: Duration, n: u64) {
        for it in &mut self.places {
            if it.until == Until::Over(n) {
                it.until = Until::Time(now.saturating_add(ROOM_KEPT));
            }
        }
    }

    /// Whether a place there waits for the next call for help.
    pub fn is_kept(&self, now: Duration, trunk: TrunkId) -> bool {
        let mut here = self.places.iter().filter(|it| it.trunk == trunk);
        here.any(|it| it.is_free(now))
    }

    /// Whether a line with so many calls has room for an ordinary one as well. `is_there` says of a
    /// call for help whether it is one of those.
    pub fn is_open(
        &self,
        now: Duration,
        trunk: TrunkId,
        (calls, most): (usize, usize),
        is_there: impl Fn(u64) -> bool,
    ) -> bool {
        let here = self.places.iter().filter(|it| it.trunk == trunk);
        let closed = here.filter(|it| it.is_free(now) || matches!(it.until, Until::Over(_)));
        let most = closed.clone().fold(most, |most, it| most.min(it.most));
        // One that is used counts with the calls.
        let is_used = |it: &&Kept| matches!(it.until, Until::Over(n) if is_there(n));
        let empty = closed.filter(|it| !is_used(it)).count();
        calls.saturating_add(empty) < most
    }

    pub fn keep_only(&mut self, lines: &BTreeSet<TrunkId>) {
        self.places.retain(|it| lines.contains(&it.trunk));
        self.guessed.retain(|trunk, _| lines.contains(trunk));
        self.ended.retain(|trunk, _| lines.contains(trunk));
    }
}
