//! All legs, and how to find one.
//!
//! Whoever works on a leg takes it out and puts it back. If something breaks in between, the leg is
//! gone and nothing is left half done.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    time::Duration,
};

use types::{DeviceId, Lane, LegId, limits};

use crate::{dialog::Leg, transaction::Key};

#[derive(Debug, Default)]
pub struct Legs {
    legs: BTreeMap<LegId, Leg>,
    timers: BTreeSet<(Duration, LegId)>,
    tags: BTreeMap<Box<str>, LegId>,
    invites: BTreeMap<Key, LegId>,
    /// Those that finish by themselves. The one that ended first is in front.
    ended: VecDeque<LegId>,
}

impl Legs {
    pub fn by_tag(&self, tag: &str) -> Option<&Leg> {
        self.legs.get(self.tags.get(tag)?)
    }

    pub fn by_invite(&self, key: &Key) -> Option<LegId> {
        self.invites.get(key).copied()
    }

    pub fn has(&self, id: LegId) -> bool {
        self.legs.contains_key(&id)
    }

    pub fn of_device(&mut self, device: &DeviceId) -> impl Iterator<Item = &mut Leg> {
        let legs = self.legs.values_mut();
        legs.filter(move |leg| leg.device == *device)
    }

    /// Its timer goes with it, so it cannot fire again and again.
    pub fn take(&mut self, id: LegId) -> Option<Leg> {
        let leg = self.legs.remove(&id)?;
        if let Some(at) = leg.next_due() {
            self.timers.remove(&(at, id));
        }
        Some(leg)
    }

    pub fn put(&mut self, now: Duration, leg: Leg) {
        let id = leg.id;
        if leg.is_over(now) {
            self.forget(&leg);
            return;
        }
        if let Some(at) = leg.next_due() {
            self.timers.insert((at, id));
        }
        self.tags.insert(leg.tag.clone(), id);
        if let Some(key) = &leg.key {
            self.invites.insert(key.clone(), id);
        }
        let has_ended = !leg.is_open();
        self.legs.insert(id, leg);
        if has_ended && !self.ended.contains(&id) {
            self.ended.push_back(id);
            self.make_room();
        }
    }

    fn make_room(&mut self) {
        while self.ended.len() > limits::ENDED_CALLS {
            let oldest = self.ended.front().copied();
            match oldest.and_then(|id| self.take(id)) {
                Some(leg) => self.forget(&leg),
                None => drop(self.ended.pop_front()),
            }
        }
    }

    fn forget(&mut self, leg: &Leg) {
        self.tags.remove(&leg.tag);
        if let Some(key) = &leg.key {
            self.invites.remove(key);
        }
        self.ended.retain(|id| *id != leg.id);
    }

    /// How many the exchange knows of.
    pub fn count_open(&self, lane: Lane) -> usize {
        let legs = self.legs.values();
        legs.filter(|leg| leg.is_open() && leg.id.lane == lane)
            .count()
    }

    pub fn due(&self, now: Duration) -> Vec<LegId> {
        let due = self.timers.iter().take_while(|(at, _)| *at <= now);
        due.map(|(_, id)| *id).collect()
    }

    pub fn next_due(&self) -> Option<Duration> {
        self.timers.first().map(|(at, _)| *at)
    }
}
