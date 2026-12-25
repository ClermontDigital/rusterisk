//! Who has a place among the calls to emergency services, and who gives way.
//!
//! What counts here are the calls that are up, so nobody has to be remembered for it, and it holds
//! for any number of callers. Only the time in which nobody takes a place from somebody is kept,
//! with the record of calls for help.

use std::{collections::BTreeSet, net::IpAddr, time::Duration};

use types::{
    Caller, DeviceId, GivenName, WayIn, Where,
    limits::{
        CALLS_PER_STRANGER, EMERGENCY_CALLS, EMERGENCY_CALLS_PER_DEVICE,
        EMERGENCY_QUIET_BEFORE_ASKING, SENTENCE_HEARD_AFTER, SENTENCE_PROTECTED, STRANGER_CALLS,
        STRANGER_CALLS_WITHOUT_LIST,
    },
};

/// Who shares places. That stays so to the end of a call, wherever its phone signs in meanwhile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Who {
    Home(DeviceId),
    /// The same device at all its other addresses together.
    Elsewhere(DeviceId),
    /// Somebody on a local network who has not signed in.
    Local(IpAddr),
    /// The same over TLS, by the name that was given.
    OverTls(GivenName),
}

impl Who {
    pub fn new(by: &Caller, address: Where, is_at_home: bool) -> Self {
        match by {
            Caller::Device(id) if is_at_home => Self::Home(id.clone()),
            Caller::Device(id) => Self::Elsewhere(id.clone()),
            Caller::Stranger(WayIn::Tls(given)) => Self::OverTls(given.clone()),
            Caller::Stranger(WayIn::LocalNetwork) | Caller::Trunk(_) => Self::Local(address.ip()),
        }
    }

    fn own_places(&self) -> usize {
        match self {
            Self::Home(_) | Self::Elsewhere(_) => EMERGENCY_CALLS_PER_DEVICE,
            Self::Local(_) | Self::OverTls(_) => CALLS_PER_STRANGER,
        }
    }

    fn is_over_tls(&self) -> bool {
        matches!(self, Self::OverTls(_))
    }
}

/// How far a call for help has come. Of a caller's own calls, the first one here gives way first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    /// It has not gone out yet, because the same caller has dialled so often.
    Waits,
    /// The caller hears that nobody can be reached for now.
    Listens,
    /// Lines are tried, and nobody has answered yet.
    Tries,
    /// Somebody has answered. This one never gives way.
    Talks,
}

/// Somebody who calls for help, and hears a sentence as long as no line can take the call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listener {
    pub who: Who,
    pub address: Where,
    pub stage: Stage,
    /// Not if others have all places that this one could have, and none of them gives way.
    pub has_place: bool,
    /// When the engine asked for the sentence, for the last time.
    pub since: Duration,
    /// When it could begin, or could begin anew. `None`: not yet.
    pub heard_since: Option<Duration>,
    /// Until it is heard whole, nobody else gets the place.
    pub is_protected: bool,
    /// How long it was heard before `since`, all times together.
    pub heard: Duration,
    /// Until then, something can still come of a line that is tried meanwhile.
    pub expects_until: Duration,
    /// All lines are tried again later.
    pub has_round: bool,
    /// Its phone sends nothing, as far as sound has said. It says so again and again as long as that
    /// is true, and not a word when only something else than sound comes again. So this does not
    /// hold for longer than until then.
    pub quiet_until: Duration,
}

/// Who gets the place of somebody who hears the sentence, if all places are taken. The first one
/// gives way first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum LeavesTo {
    /// They have heard it whole, or have had enough time for that, and nothing more is tried.
    Anybody,
    /// Their time is used up.
    SomebodyWithTime,
    Nobody,
}

impl Listener {
    /// The engine asks for the sentence. Its time is not there again only because it begins anew.
    pub fn begins_to_listen(&mut self, now: Duration) {
        self.stops_listening(now);
        self.is_protected &= !self.has_had_its_time(now);
        self.stage = Stage::Listens;
        self.since = now;
        self.heard_since = None;
    }

    /// It rings, so there is no sentence.
    pub fn stops_listening(&mut self, now: Duration) {
        self.heard = self.listened(now);
        self.stage = Stage::Tries;
    }

    fn listened(&self, now: Duration) -> Duration {
        let time = match self.stage {
            Stage::Listens => now.saturating_sub(self.since),
            Stage::Waits | Stage::Tries | Stage::Talks => Duration::ZERO,
        };
        self.heard.saturating_add(time)
    }

    /// A call can last longer than it takes until the time of its caller is there again. But that is
    /// for the next one.
    pub fn has_had_its_time(&self, now: Duration) -> bool {
        self.listened(now) >= SENTENCE_PROTECTED
    }

    /// It keeps its place for the lines that are tried later, as long as its caller has time.
    pub fn waits_for_a_round(&self) -> bool {
        self.stage == Stage::Listens && self.has_round
    }

    pub fn falls_quiet(&mut self, now: Duration) {
        self.quiet_until = now.saturating_add(EMERGENCY_QUIET_BEFORE_ASKING);
    }

    pub fn is_heard(&mut self) {
        self.quiet_until = Duration::ZERO;
    }

    fn is_quiet(&self, now: Duration) -> bool {
        now < self.quiet_until
    }

    /// `has_time`: some is left to its caller.
    fn leaves_to(&self, now: Duration, has_time: bool) -> LeavesTo {
        let is_past = |since: Duration, time| since.saturating_add(time) <= now;
        let is_heard = |since| is_past(since, SENTENCE_HEARD_AFTER);
        // The phone may never say where it listens, or let the sentence begin again and again.
        let has_begun_in_time = self.heard_since.is_some() && self.is_protected;
        let is_whole = self.heard_since.is_some_and(is_heard)
            || (!has_begun_in_time && is_past(self.since, SENTENCE_PROTECTED));
        let is_protected = match is_whole {
            true => self.has_round && has_time && !self.has_had_its_time(now),
            false => self.is_protected,
        };
        if is_protected || now < self.expects_until {
            LeavesTo::Nobody
        } else if is_whole && !self.has_round {
            LeavesTo::Anybody
        } else {
            LeavesTo::SomebodyWithTime
        }
    }
}

/// What a new call finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Room {
    Free,
    /// There is a place as soon as this call is over.
    InPlaceOf(u64),
    /// This caller has all places that they can have, and none of those calls gives way. The
    /// sentence needs no place, so they hear it all the same.
    OnlyToListen,
    /// Others have all places.
    Taken,
}

/// Somebody who calls for help now.
#[derive(Debug)]
pub struct New {
    pub who: Who,
    pub address: Where,
    /// Whether some of the time is left in which their calls are protected. Nobody else's sentence
    /// is cut short for somebody without.
    pub has_time: bool,
    /// Of the calls that wait for a round, those whose callers have none left.
    pub without_time: BTreeSet<u64>,
    pub now: Duration,
}

impl New {
    /// `calls` are all that are up, by their numbers. A later call has a higher one.
    pub fn room<'a>(
        &self,
        calls: impl Iterator<Item = (u64, &'a Listener)>,
        nobody_can_sign_in: bool,
    ) -> Room {
        let calls: Vec<_> = calls.filter(|(_, call)| call.has_place).collect();
        let own = calls.iter().filter(|(_, call)| call.who == self.who);
        let own: Vec<_> = own.copied().collect();
        // Both would go out at the same moment.
        let mut waits = own.iter().filter(|(_, call)| call.stage == Stage::Waits);
        if let Some((n, _)) = waits.find(|(_, call)| self.is_given_up(call)) {
            return Room::InPlaceOf(*n);
        }
        if own.len() >= self.who.own_places() {
            return self
                .instead_of_own(&own)
                .map_or(Room::OnlyToListen, Room::InPlaceOf);
        }
        let of = |is_one: fn(&Who) -> bool| calls.iter().filter(move |(_, it)| is_one(&it.who));
        let is_local = |who: &Who| matches!(who, Who::Local(_));
        let is_full = calls.len() >= EMERGENCY_CALLS;
        match &self.who {
            Who::OverTls(_) if is_full || of(Who::is_over_tls).count() >= STRANGER_CALLS => {
                // These never take a place from anybody.
                Room::Taken
            }
            Who::Local(_) if of(is_local).count() >= most_local(nobody_can_sign_in) => {
                self.instead_of_others(of(is_local))
            }
            _ if is_full => self.instead_of_others(calls.iter()),
            _ => Room::Free,
        }
    }

    /// Their own calls from the same address that have no place. Nothing else would end them.
    pub fn given_up<'a>(&self, calls: impl Iterator<Item = (u64, &'a Listener)>) -> Vec<u64> {
        let own = calls.filter(|(_, call)| !call.has_place && self.is_given_up(call));
        own.map(|(n, _)| n).collect()
    }

    /// Whoever dials again at the same address has given up what they had. Over TLS that holds only
    /// for a silent call, as in `instead_of_own`.
    fn is_given_up(&self, call: &Listener) -> bool {
        let is_own = call.who == self.who && call.address == self.address;
        is_own && (call.is_quiet(self.now) || !self.who.is_over_tls())
    }

    /// The oldest of their own calls from the same address, because whoever dials again has given
    /// up the one before. One that hears the sentence goes before one that still tries its lines,
    /// and one in which somebody has answered never goes. At its other addresses a device can be in
    /// several places at once, and there everybody has one call before anybody has two.
    fn instead_of_own(&self, own: &[(u64, &Listener)]) -> Option<u64> {
        let is_second = |(n, call): &(u64, &Listener)| {
            let mut others = own.iter().filter(|(other, _)| other != n);
            others.any(|(_, other)| other.address == call.address)
        };
        let oldest = |gives_way: &dyn Fn(&(u64, &Listener)) -> bool| {
            let calls = own.iter().filter(|(_, call)| call.stage != Stage::Talks);
            let calls = calls.filter(|call| gives_way(call));
            let first = calls.map(|(n, call)| (call.stage, *n)).min();
            first.map(|(_, n)| n)
        };
        if self.who.is_over_tls() {
            // Anybody can give a name. So the call of whoever gave it first goes on as long as
            // something comes from there.
            return oldest(&|(_, call)| call.is_quiet(self.now));
        }
        oldest(&|(_, call)| call.address == self.address).or_else(|| oldest(&is_second))
    }

    /// Only those that hear the sentence give way. One over TLS goes first in any case. All others
    /// keep their place as long as something can come of a line that is tried, and until they have
    /// heard the sentence whole. If their lines are tried again later, they keep it as long as they
    /// have time left, and after that somebody without time does not get it either. Then those go
    /// first for whom nothing more is tried, and of them the one that has heard it longest.
    fn instead_of_others<'a>(&self, calls: impl Iterator<Item = &'a (u64, &'a Listener)>) -> Room {
        let calls = calls.filter(|(_, call)| call.stage == Stage::Listens);
        let give_way = calls.filter_map(|(n, call)| {
            let is_over_tls = call.who.is_over_tls();
            let has_time = !self.without_time.contains(n);
            let to = call.leaves_to(self.now, has_time);
            let gives_way = match to {
                LeavesTo::Anybody => true,
                LeavesTo::SomebodyWithTime => is_over_tls || self.has_time,
                LeavesTo::Nobody => is_over_tls,
            };
            let since = call.heard_since.unwrap_or(call.since);
            gives_way.then_some((!is_over_tls, to, call.has_round, since, *n))
        });
        give_way
            .min()
            .map_or(Room::Taken, |(.., n)| Room::InPlaceOf(n))
    }
}

/// How many on local networks can have a place without a sign-in. While nobody can sign in, that is
/// the whole office.
fn most_local(nobody_can_sign_in: bool) -> usize {
    if nobody_can_sign_in {
        STRANGER_CALLS_WITHOUT_LIST
    } else {
        STRANGER_CALLS
    }
}
