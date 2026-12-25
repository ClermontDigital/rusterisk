//! All legs, and how to find one.
//!
//! Whoever works on a leg takes it out and puts it back. If something breaks in between, nothing of
//! it is left here.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    net::IpAddr,
    time::Duration,
};

use types::{Caller, DeviceId, Lane, LegId, TrunkId, limits};

use crate::{
    Path,
    known::Known,
    leg::Leg,
    message::{Replaces, Request},
    transaction::Key,
    whose::Whose,
};

#[derive(Debug, Default)]
pub struct Legs {
    legs: BTreeMap<LegId, Leg>,
    timers: BTreeSet<(Duration, LegId)>,
    tags: BTreeMap<Box<str>, LegId>,
    invites: BTreeMap<Key, LegId>,
    /// Those that finish by themselves, and until when.
    ended: BTreeMap<Lane, BTreeSet<(Duration, LegId)>>,
    /// Where the other ends of those are that are open.
    known: Known,
}

impl Legs {
    pub fn get(&self, id: LegId) -> Option<&Leg> {
        self.legs.get(&id)
    }

    pub fn by_tag(&self, tag: &str) -> Option<&Leg> {
        self.legs.get(self.tags.get(tag)?)
    }

    pub fn by_invite(&self, key: &Key) -> Option<LegId> {
        self.invites.get(key).copied()
    }

    /// The open leg that a phone names with this.
    pub fn named(&self, name: &Replaces) -> Option<&Leg> {
        let tags = [
            (&name.to_tag, &name.from_tag),
            (&name.from_tag, &name.to_tag),
        ];
        tags.into_iter().find_map(|(ours, theirs)| {
            let leg = self.by_tag(ours)?;
            let is_it = leg.is_open() && leg.is_named(&name.call_id, theirs);
            is_it.then_some(leg)
        })
    }

    /// Whether an open call on this line has begun with the same request. A provider can send one to
    /// us by two ways, and the phones must ring only once.
    pub fn is_here_already(&self, line: TrunkId, request: &Request) -> bool {
        let on_line = Caller::Trunk(line);
        let mut open = self.iter().filter(|leg| leg.is_open());
        open.any(|leg| leg.peer == on_line && leg.has_begun_with(request))
    }

    /// Whether a leg whose requests no device counts may ask for something now.
    pub fn may_ask(&mut self, now: Duration, id: LegId) -> bool {
        let leg = self.legs.get_mut(&id);
        leg.is_some_and(|leg| leg.asks.take(now, limits::REQUESTS_PER_SECOND))
    }

    pub fn has(&self, id: LegId) -> bool {
        self.legs.contains_key(&id)
    }

    pub fn is_open(&self, id: LegId) -> bool {
        self.legs.get(&id).is_some_and(Leg::is_open)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Leg> {
        self.legs.values()
    }

    /// The phone of this device has not replied to the usual question for a while.
    pub fn phone_is_late(&mut self, device: &DeviceId, path: Path) {
        for leg in self.legs.values_mut() {
            if leg.device() == Some(device) {
                leg.phone_is_late(path);
            }
        }
    }

    /// The device has signed in there.
    pub fn phone_is_at(&mut self, device: &DeviceId, path: Path, was_at: Option<Path>, anew: bool) {
        for leg in self.legs.values_mut() {
            if leg.device() == Some(device) {
                let before = leg.path;
                leg.phone_is_at(path, was_at, anew);
                if leg.is_open() {
                    self.known.goes(before);
                    self.known.comes(leg.path);
                }
            }
        }
    }

    /// Whether the other end of an open leg is at this address.
    pub fn knows(&self, address: IpAddr) -> bool {
        self.known.has(address)
    }

    /// The addresses at which no open leg ends any more since this was last asked.
    pub fn gone(&mut self) -> BTreeSet<IpAddr> {
        self.known.gone()
    }

    /// Its timer goes with it, so it cannot fire again and again.
    pub fn take(&mut self, id: LegId) -> Option<Leg> {
        let leg = self.legs.remove(&id)?;
        self.tags.remove(&leg.tag);
        if let Some(key) = &leg.key {
            self.invites.remove(key);
        }
        if let Some(at) = leg.next_due() {
            self.timers.remove(&(at, id));
        }
        if let Some(at) = leg.forgotten_at()
            && let Some(ended) = self.ended.get_mut(&id.lane)
        {
            ended.remove(&(at, id));
            if ended.is_empty() {
                self.ended.remove(&id.lane);
            }
        }
        if leg.is_open() {
            self.known.goes(leg.path);
        }
        Some(leg)
    }

    /// Unless nothing has to be kept of it any more.
    pub fn put(&mut self, now: Duration, mut leg: Leg) {
        let id = leg.id;
        if leg.is_over(now) || (!leg.is_open() && !leg.shrink()) {
            return;
        }
        self.tags.insert(leg.tag.clone(), id);
        if let Some(key) = leg.key {
            self.invites.insert(key, id);
        }
        if let Some(at) = leg.next_due() {
            self.timers.insert((at, id));
        }
        if let Some(at) = leg.forgotten_at() {
            self.ended.entry(id.lane).or_default().insert((at, id));
        }
        if leg.is_open() {
            self.known.comes(leg.path);
        }
        self.legs.insert(id, leg);
        while let Some(id) = self.gives_way(id.lane) {
            self.take(id);
        }
    }

    /// Which one has to go, if too many of this lane have ended. Calls for help and all others have
    /// room of their own, so none of them ever gives way to one of the others.
    ///
    /// Those in which everything is said go first. Of them, and then of the others, it is the
    /// oldest one of whoever has the most. So the last messages of a call never give way to another
    /// phone that calls again and again. Among calls for help, those on a line go last: if 000
    /// answers one that has ended, it has to hear that nobody is there any more.
    fn gives_way(&self, lane: Lane) -> Option<LegId> {
        let ended = self.ended.get(&lane)?;
        if ended.len() <= limits::ENDED_CALLS {
            return None;
        }
        let mut shares = BTreeMap::new();
        for ended in ended {
            let (_, id) = ended;
            let leg = self.legs.get(id)?;
            let share = shares.entry((leg.owes_nothing(), &leg.peer));
            let (count, _) = share.or_insert((0_usize, Reverse(ended)));
            *count += 1;
        }
        let goes_last = |peer: &Caller| lane == Lane::Emergency && matches!(peer, Caller::Trunk(_));
        let shares = shares.into_iter();
        let shares = shares.map(|((owes_nothing, peer), share)| {
            let comes_first = (owes_nothing, !goes_last(peer));
            (comes_first, share)
        });
        let (_, (_, Reverse((_, id)))) = shares.max()?;
        Some(*id)
    }

    /// How many the exchange knows of.
    pub fn count_open(&self, lane: Lane) -> usize {
        let is_open = |leg: &&Leg| leg.is_open() && leg.id.lane == lane;
        self.iter().filter(is_open).count()
    }

    /// Whether there is room for one more call for help of this one. The calls themselves are
    /// counted, so nobody has to be remembered for it, and it holds for any number of addresses.
    ///
    /// Strangers on local networks and those over TLS take no room from each other. While nobody
    /// can sign in, a whole office are strangers on a local network, so there is more room for
    /// those, and only for those.
    pub fn have_room_for(&self, whose: &Whose, nobody_can_sign_in: bool) -> bool {
        let open = || self.iter().filter(|leg| leg.is_open());
        let all = || open().filter_map(|leg| leg.whose.as_ref());
        let own = all().filter(|it| *it == whose).count();
        match whose {
            Whose::Home(_) | Whose::Elsewhere(_) => own < limits::EMERGENCY_LEGS_PER_DEVICE,
            Whose::Local(_) => {
                let local = all().filter(|it| matches!(it, Whose::Local(_))).count();
                let most = match nobody_can_sign_in {
                    true => limits::STRANGER_LEGS_WITHOUT_LIST,
                    false => limits::STRANGER_LEGS,
                };
                own < limits::LEGS_PER_STRANGER && local < most
            }
            Whose::Tls(_) => {
                let tls = all().filter(|it| matches!(it, Whose::Tls(_))).count();
                own < limits::LEGS_PER_STRANGER && tls < limits::STRANGER_LEGS
            }
        }
    }

    pub fn due(&self, now: Duration) -> Vec<LegId> {
        let due = self.timers.iter().take_while(|(at, _)| *at <= now);
        due.map(|(_, id)| *id).collect()
    }

    pub fn next_due(&self) -> Option<Duration> {
        self.timers.first().map(|(at, _)| *at)
    }
}
