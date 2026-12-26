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
    /// How many calls a provider allows on a line, as far as a guess has shown.
    limits: BTreeMap<TrunkId, Limit>,
    /// When a call has ended on a line that was free by our count.
    guessed: BTreeMap<TrunkId, Duration>,
    /// When one has ended for somebody who has not signed in, on any line.
    for_strangers: Option<Duration>,
    /// When we have ended a call there for the last time, for whatever reason.
    ended: BTreeMap<TrunkId, Duration>,
}

/// One that is kept for calls to emergency services.
#[derive(Debug)]
struct Kept {
    trunk: TrunkId,
    until: Until,
    proof: Proof,
}

/// The provider can allow fewer calls than the site says. How many there were on the line when it
/// refused another one is the best guess.
#[derive(Debug)]
struct Limit {
    most: usize,
    /// The call for help that has guessed.
    by: u64,
    /// Until some time after that one, whoever has its place later. Otherwise a wrong guess would
    /// hold for as long as somebody dials now and then.
    until: Option<Duration>,
    proof: Proof,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Until {
    /// This call for help has it.
    Over(u64),
    Time(Duration),
}

/// Whether it has helped that an ordinary call has ended. If not, the line refuses for some other
/// reason, and nobody has to do without a place for that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Proof {
    /// The line is still being tried.
    Open,
    /// It has refused each time. It can still ring in a later round.
    Failed,
    /// It has rung or answered, or it was full by our own count.
    Good,
}

impl Proof {
    /// What the line has done for the call for help that this is about.
    fn hears(&mut self, does: Does) {
        *self = match (*self, does) {
            (Self::Good, _) | (_, Does::Rings) => Self::Good,
            (_, Does::Nothing) => Self::Failed,
            (it, Does::IsTried) => it,
        };
    }
}

/// How far a call for help has come on a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Does {
    /// It is called, or will be in a moment.
    IsTried,
    /// Or it has answered.
    Rings,
    /// It has refused, or has ended, and is not tried again for now.
    Nothing,
}

/// How an ordinary call has ended for one for help.
#[derive(Debug, Clone, Copy)]
pub struct Made {
    /// The call for help.
    pub by: u64,
    /// Whether that one was made by a device that has signed in.
    pub is_signed: bool,
    /// Whether the line was full by our count. If not, this is a guess.
    pub is_full: bool,
    /// So many calls were there before.
    pub calls: usize,
}

impl Kept {
    fn is_free(&self, now: Duration) -> bool {
        matches!(self.until, Until::Time(until) if until > now)
    }

    /// Whether no ordinary call can have it.
    fn is_closed(&self, now: Duration) -> bool {
        let is_kept = self.is_free(now) || matches!(self.until, Until::Over(_));
        is_kept && self.proof != Proof::Failed
    }
}

impl Limit {
    fn holds(&self, now: Duration) -> bool {
        self.until.is_none_or(|until| until > now)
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

    /// The call for help with this number is tried on this line. `made`: a call has ended there for
    /// it. This is a new place, unless there is one already.
    pub fn takes(&mut self, now: Duration, trunk: TrunkId, n: u64, made: Option<Made>) {
        if let Some(made) = made {
            self.has_made(now, trunk, made);
        }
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
        } else if let Some(made) = made {
            let proof = match made.is_full {
                true => Proof::Good,
                false => Proof::Open,
            };
            self.places.push(Kept {
                trunk,
                until,
                proof,
            });
        }
    }

    fn has_made(&mut self, now: Duration, trunk: TrunkId, made: Made) {
        if !made.is_full {
            self.guessed.insert(trunk, now);
            self.limits.insert(
                trunk,
                Limit {
                    most: made.calls,
                    by: made.by,
                    until: None,
                    proof: Proof::Open,
                },
            );
        }
        if !made.is_signed {
            self.for_strangers = Some(now);
        }
    }

    /// How far this call for help has come on each line where a call has ended for it.
    pub fn hears(&mut self, n: u64, does: impl Fn(TrunkId) -> Does) {
        let places = self.places.iter_mut();
        for it in places.filter(|it| it.until == Until::Over(n)) {
            it.proof.hears(does(it.trunk));
        }
        let limits = self.limits.iter_mut();
        for (trunk, limit) in limits.filter(|(_, it)| it.by == n && it.until.is_none()) {
            limit.proof.hears(does(*trunk));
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

    /// This call for help is over. Its place stays closed, and any other one on that line that is
    /// empty opens now. Otherwise a few short calls could close a whole line.
    pub fn over(&mut self, now: Duration, n: u64) {
        let until = now.saturating_add(ROOM_KEPT);
        let is_its = |it: &&Kept| it.until == Until::Over(n) && it.proof == Proof::Good;
        let its = self.places.iter().filter(is_its).map(|it| it.trunk);
        let its: BTreeSet<_> = its.collect();
        self.places.retain_mut(|it| match it.until {
            Until::Over(by) if by == n => {
                it.until = Until::Time(until);
                it.proof == Proof::Good
            }
            Until::Over(_) => true,
            Until::Time(_) => !its.contains(&it.trunk),
        });
        self.limits.retain(|_, it| {
            if it.by == n {
                it.until.get_or_insert(until);
            }
            it.by != n || it.proof == Proof::Good
        });
    }

    /// Whether a place there waits for the next call for help.
    pub fn is_kept(&self, now: Duration, trunk: TrunkId) -> bool {
        let mut here = self.places.iter().filter(|it| it.trunk == trunk);
        here.any(|it| it.is_free(now))
    }

    /// How many calls this line can have if the site says `most`. A guess counts only once it has
    /// helped.
    pub fn most(&self, now: Duration, trunk: TrunkId, most: usize) -> usize {
        let limit = self.limit(now, trunk);
        let limit = limit.filter(|it| it.proof == Proof::Good);
        limit.map_or(most, |it| most.min(it.most))
    }

    fn limit(&self, now: Duration, trunk: TrunkId) -> Option<&Limit> {
        self.limits.get(&trunk).filter(|it| it.holds(now))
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
        let limit = self.limit(now, trunk);
        let limit = limit.filter(|it| it.proof != Proof::Failed);
        let most = limit.map_or(most, |it| most.min(it.most));
        let here = self.places.iter().filter(|it| it.trunk == trunk);
        let closed = here.filter(|it| it.is_closed(now));
        // One that is used counts with the calls.
        let is_used = |it: &&Kept| matches!(it.until, Until::Over(n) if is_there(n));
        let empty = closed.filter(|it| !is_used(it)).count();
        calls.saturating_add(empty) < most
    }

    pub fn keep_only(&mut self, lines: &BTreeSet<TrunkId>) {
        self.places.retain(|it| lines.contains(&it.trunk));
        self.limits.retain(|trunk, _| lines.contains(trunk));
        self.guessed.retain(|trunk, _| lines.contains(trunk));
        self.ended.retain(|trunk, _| lines.contains(trunk));
    }
}
