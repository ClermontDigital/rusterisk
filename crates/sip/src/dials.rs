//! How often somebody can call for help within a second, and what the exchange hears of the calls
//! that nobody takes.
//!
//! A device counts at its home, and once more at all its other addresses together. Everybody else
//! is a stranger, and counts alone and with all others who have come the same way. The first so
//! many strangers have a place of their own. One more counts only with all others then, and nobody
//! loses a call because there is no place.

use std::{collections::BTreeMap, time::Duration};

use types::{SignalEvent, limits};

use crate::{pace::Pace, whose::Whose};

#[derive(Debug, Default)]
pub struct Dials {
    devices: BTreeMap<Whose, Count>,
    local: Strangers,
    over_tls: Strangers,
    /// Nothing that waits can be told before this.
    next: Option<Duration>,
}

/// Those who have come the same way.
#[derive(Debug, Default)]
struct Strangers {
    /// Whoever has a place keeps it for as long as the last challenge can be answered.
    each: BTreeMap<Whose, Count>,
    all: Count,
    /// When the exchange has heard of one of them alone.
    told: Pace,
}

/// What counts together.
#[derive(Debug, Default)]
struct Count {
    dials: Pace,
    last: Duration,
    told_at: Option<Duration>,
    /// An `InVain` of which the exchange has not heard yet. In a box, because hardly anybody has
    /// one.
    waits: Option<Box<SignalEvent>>,
}

/// Whether a call for help goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dial {
    /// The call can still be refused for another reason.
    Taken,
    TooMany,
    /// All strangers together dial too often.
    TooManyOfAll,
}

/// A call for help that nobody takes.
#[derive(Debug, Clone)]
pub struct InVain {
    pub whose: Whose,
    pub dial: Dial,
    /// `SignalEvent::InVain`.
    pub event: SignalEvent,
}

impl Dials {
    /// Somebody calls for help, and has signed the call or at least answered a challenge.
    pub fn take(&mut self, now: Duration, whose: &Whose) -> Dial {
        match whose {
            Whose::Home(_) | Whose::Elsewhere(_) => {
                // Only phones of the site get here, so there is always a place.
                if self.devices.len() >= limits::DEVICES {
                    self.devices.retain(|_, count| !count.is_over(now));
                }
                let count = self.devices.entry(whose.clone()).or_default();
                match count.take(now, limits::EMERGENCY_DIALS_PER_SECOND) {
                    true => Dial::Taken,
                    false => Dial::TooMany,
                }
            }
            Whose::Local(_) => self.local.take(now, whose),
            Whose::Tls(_) => self.over_tls.take(now, whose),
        }
    }

    /// The exchange hears of it at once, or within a second together with others.
    pub fn in_vain(&mut self, now: Duration, call: InVain, out: &mut Vec<SignalEvent>) {
        let next = &mut self.next;
        match call.whose {
            Whose::Home(_) | Whose::Elsewhere(_) => {
                let count = self.devices.entry(call.whose).or_default();
                count.add(call.event);
                out.extend(count.let_go(now, next));
            }
            Whose::Local(_) => self.local.in_vain(now, call, next, out),
            Whose::Tls(_) => self.over_tls.in_vain(now, call, next, out),
        }
    }

    pub fn next_due(&self) -> Option<Duration> {
        self.next
    }

    pub fn due(&mut self, now: Duration, out: &mut Vec<SignalEvent>) {
        if self.next.is_none_or(|next| next > now) {
            return;
        }
        self.next = None;
        let next = &mut self.next;
        for count in self.devices.values_mut() {
            out.extend(count.let_go(now, next));
        }
        self.local.due(now, next, out);
        self.over_tls.due(now, next, out);
    }
}

impl Strangers {
    /// All are asked first. So whoever is refused alone uses up nothing of the others.
    fn take(&mut self, now: Duration, whose: &Whose) -> Dial {
        const MOST: usize = limits::EMERGENCY_DIALS_PER_SECOND;
        if !self.all.dials.has_room(now, MOST) {
            return Dial::TooManyOfAll;
        }
        let place = self.place(now, whose);
        if place.is_some_and(|count| !count.take(now, limits::DIALS_PER_SECOND_OF_STRANGER)) {
            return Dial::TooMany;
        }
        self.all.take(now, MOST);
        Dial::Taken
    }

    fn place(&mut self, now: Duration, whose: &Whose) -> Option<&mut Count> {
        let is_full = |each: &BTreeMap<_, _>| each.len() >= limits::STRANGERS_COUNTED;
        if is_full(&self.each) && !self.each.contains_key(whose) {
            self.each.retain(|_, count| !count.is_over(now));
            if is_full(&self.each) {
                return None;
            }
        }
        Some(self.each.entry(whose.clone()).or_default())
    }

    fn in_vain(
        &mut self,
        now: Duration,
        call: InVain,
        next: &mut Option<Duration>,
        out: &mut Vec<SignalEvent>,
    ) {
        let own = self.each.get_mut(&call.whose);
        match own.filter(|_| call.dial != Dial::TooManyOfAll) {
            Some(count) => {
                count.add(call.event);
                let event = count.let_go(now, next);
                self.tell(now, event, out);
            }
            None => self.all.add(call.event),
        }
        out.extend(self.all.let_go(now, next));
    }

    fn due(&mut self, now: Duration, next: &mut Option<Duration>, out: &mut Vec<SignalEvent>) {
        let each = self.each.values_mut();
        let events: Vec<_> = each.filter_map(|count| count.let_go(now, next)).collect();
        for event in events {
            self.tell(now, Some(event), out);
        }
        out.extend(self.all.let_go(now, next));
    }

    /// Beyond as many as are taken in a second, they are a number with all others. So the exchange
    /// never hears more than that, and one for all, however many strangers there are.
    fn tell(&mut self, now: Duration, event: Option<SignalEvent>, out: &mut Vec<SignalEvent>) {
        let Some(event) = event else { return };
        if self.told.take(now, limits::EMERGENCY_DIALS_PER_SECOND) {
            out.push(event);
        } else {
            self.all.add(event);
        }
    }
}

impl Count {
    fn take(&mut self, now: Duration, most: usize) -> bool {
        self.last = now;
        self.dials.take(now, most)
    }

    /// No challenge from before can be answered any more, and nothing waits.
    fn is_over(&self, now: Duration) -> bool {
        let until = self.last.saturating_add(limits::CHALLENGE_TIME);
        until <= now && self.waits.is_none()
    }

    /// The first one that waits says who it was. The others are a number in it.
    fn add(&mut self, event: SignalEvent) {
        match (self.waits.as_deref_mut(), &event) {
            (Some(SignalEvent::InVain { count, .. }), SignalEvent::InVain { count: more, .. }) => {
                *count = count.saturating_add(*more)
            }
            _ => self.waits = Some(Box::new(event)),
        }
    }

    /// Gives what waits, if it is time. If it is not, `next` says when at the latest.
    fn let_go(&mut self, now: Duration, next: &mut Option<Duration>) -> Option<SignalEvent> {
        let event = self.waits.take()?;
        let until = self
            .told_at
            .map(|at| at.saturating_add(limits::IN_VAIN_EVERY));
        if let Some(until) = until.filter(|until| *until > now) {
            self.waits = Some(event);
            *next = Some(next.map_or(until, |next| next.min(until)));
            return None;
        }
        self.told_at = Some(now);
        Some(*event)
    }
}

#[cfg(test)]
mod tests {
    use std::net::IpAddr;

    use types::{Caller, DeviceId, Dialled, GivenName, RecordId, Repeatable, WayIn};

    use super::*;

    const SECOND: Duration = Duration::from_secs(1);
    const OF_ALL: usize = limits::EMERGENCY_DIALS_PER_SECOND;
    const OF_ONE: usize = limits::DIALS_PER_SECOND_OF_STRANGER;
    /// Both ways in.
    const WAYS: [fn(usize) -> Whose; 2] = [local, over_tls];

    fn local(n: usize) -> Whose {
        let [.., high, low] = n.to_be_bytes();
        Whose::Local([192, 168, high, low].into())
    }

    fn id(n: usize) -> DeviceId {
        DeviceId::parse(&format!("d{n:016x}")).unwrap()
    }

    fn over_tls(n: usize) -> Whose {
        Whose::Tls(GivenName::new(id(n)))
    }

    /// Dials, and the exchange that hears of them.
    struct World {
        dials: Dials,
        now: Duration,
        refused: u32,
        /// When it was, and for how many calls it stands.
        heard: Vec<(Duration, u32)>,
    }

    impl World {
        fn new() -> Self {
            Self {
                dials: Dials::default(),
                now: 1000 * SECOND,
                refused: 0,
                heard: Vec::new(),
            }
        }

        fn take(&mut self, whose: &Whose) -> Dial {
            self.dials.take(self.now, whose)
        }

        fn act(&mut self, act: impl FnOnce(&mut Dials, Duration, &mut Vec<SignalEvent>)) {
            let mut out = Vec::new();
            act(&mut self.dials, self.now, &mut out);
            assert!(self.dials.next_due().is_none_or(|next| next > self.now));
            for event in out {
                let SignalEvent::InVain { count, .. } = event else {
                    panic!("{event:?}");
                };
                self.heard.push((self.now, count));
            }
        }

        fn in_vain(&mut self, whose: &Whose, dial: Dial) {
            let address = match whose {
                Whose::Local(address) => *address,
                _ => IpAddr::from([192, 168, 1, 11]),
            };
            let event = SignalEvent::InVain {
                record: RecordId::generate(&mut Repeatable::new(1)),
                from: Caller::Stranger(WayIn::LocalNetwork),
                address,
                is_at_home: false,
                dialled: Dialled::parse("000").unwrap(),
                count: 1,
            };
            let whose = whose.clone();
            self.refused += 1;
            self.act(|dials, now, out| dials.in_vain(now, InVain { whose, dial, event }, out));
        }

        /// Whatever these limits say, there is no room for the call.
        fn dials_in_vain(&mut self, whose: &Whose) {
            let dial = self.take(whose);
            self.in_vain(whose, dial);
        }

        fn wait(&mut self, time: Duration) {
            let end = self.now + time;
            while let Some(next) = self.dials.next_due().filter(|next| *next <= end) {
                self.now = next;
                self.act(Dials::due);
            }
            self.now = end;
        }

        /// The most that the exchange has heard within a second. It has heard of all, too.
        fn most_within_a_second(&mut self) -> usize {
            self.wait(2 * SECOND);
            assert_eq!(self.dials.next_due(), None);
            let counts = self.heard.iter().map(|(_, count)| count);
            assert_eq!(counts.sum::<u32>(), self.refused);
            let within = |end: Duration| {
                let times = self.heard.iter().map(|(at, _)| *at);
                times.filter(|at| *at <= end && *at + SECOND > end).count()
            };
            let all = self.heard.iter().map(|(at, _)| within(*at));
            all.max().unwrap_or_default()
        }
    }

    #[test]
    fn a_device_dials_twenty_times_a_second_at_home_and_elsewhere() {
        let mut world = World::new();
        let all = [
            Whose::Home(id(1)),
            Whose::Elsewhere(id(1)),
            Whose::Home(id(2)),
        ];
        for _ in 0..2 {
            for whose in &all {
                for n in 0..30 {
                    let expected = if n < OF_ALL {
                        Dial::Taken
                    } else {
                        Dial::TooMany
                    };
                    assert_eq!(world.take(whose), expected, "{whose:?} {n}");
                }
            }
            for who in WAYS {
                assert_eq!(world.take(&who(1)), Dial::Taken);
            }
            world.wait(SECOND);
        }
    }

    #[test]
    fn a_stranger_who_dials_too_often_takes_nothing_from_the_others() {
        for (who, other_way) in [(WAYS[0], WAYS[1]), (WAYS[1], WAYS[0])] {
            let mut world = World::new();
            for _ in 0..2 {
                for n in 0..100 {
                    let expected = if n < OF_ONE {
                        Dial::Taken
                    } else {
                        Dial::TooMany
                    };
                    assert_eq!(world.take(&who(0)), expected, "{n}");
                }
                // What was refused does not count among all.
                for n in OF_ONE..OF_ALL {
                    assert_eq!(world.take(&who(n)), Dial::Taken, "{n}");
                }
                assert_eq!(world.take(&who(0)), Dial::TooManyOfAll);
                assert_eq!(world.take(&who(100)), Dial::TooManyOfAll);
                assert_eq!(world.take(&other_way(0)), Dial::Taken);
                assert_eq!(world.take(&Whose::Home(id(0))), Dial::Taken);
                world.wait(SECOND);
            }
        }
    }

    #[test]
    fn the_exchange_hears_once_a_second_of_each_and_of_every_call() {
        for whose in [
            Whose::Home(id(1)),
            Whose::Elsewhere(id(1)),
            local(1),
            over_tls(1),
        ] {
            let mut world = World::new();
            let start = world.now;
            // The first one at once, and then how many there were since.
            for _ in 0..10 {
                world.dials_in_vain(&whose);
                world.wait(SECOND / 4);
            }
            // Nobody else has to wait for that.
            world.dials_in_vain(&Whose::Home(id(2)));
            world.wait(10 * SECOND);
            world.dials_in_vain(&whose);
            let after = |time: Duration| start + time;
            let heard = [
                (after(Duration::ZERO), 1),
                (after(SECOND), 3),
                (after(2 * SECOND), 4),
                (after(5 * SECOND / 2), 1),
                (after(3 * SECOND), 2),
                (after(25 * SECOND / 2), 1),
            ];
            assert_eq!(world.heard, heard, "{whose:?}");
        }
    }

    #[test]
    fn the_exchange_hears_of_at_most_21_strangers_a_second() {
        for who in WAYS {
            // Each of a hundred dials five times a second.
            let mut world = World::new();
            for n in 0..5000 {
                world.dials_in_vain(&who(n % 100));
                world.wait(SECOND / 500);
            }
            let most = world.most_within_a_second();
            assert!((OF_ALL..=OF_ALL + 1).contains(&most), "{most}");
            // Those that go beyond the limit for all are one number in each second.
            let numbers = world.heard.iter().filter(|(_, count)| *count > 1).count();
            assert!(numbers <= 12, "{numbers}");

            // Some wait from the second before while new ones come.
            let mut world = World::new();
            for n in 0..20 {
                let (strangers, times) = [(OF_ALL / OF_ONE, OF_ONE + 1), (OF_ALL, 1)][n % 2];
                for stranger in 0..strangers {
                    for _ in 0..times {
                        world.dials_in_vain(&who(100 * n + stranger));
                    }
                }
                world.wait(SECOND);
            }
            let most = world.most_within_a_second();
            assert!((OF_ALL..=OF_ALL + 1).contains(&most), "{most}");
        }
    }

    #[test]
    fn whoever_has_a_place_keeps_it_and_the_next_one_calls_all_the_same() {
        for who in WAYS {
            let mut world = World::new();
            let count =
                |world: &World| [&world.dials.local, &world.dials.over_tls].map(|it| it.each.len());
            for n in 0..limits::STRANGERS_COUNTED {
                assert_eq!(world.take(&who(n)), Dial::Taken);
                world.wait(SECOND / 10);
            }
            let full = count(&world);
            assert_eq!(full.iter().sum::<usize>(), limits::STRANGERS_COUNTED);
            world.wait(SECOND);
            // Nobody counts it alone, only among all.
            let next = who(5000);
            for _ in 0..OF_ALL {
                assert_eq!(world.take(&next), Dial::Taken);
            }
            assert_eq!(world.take(&next), Dial::TooManyOfAll);
            world.wait(SECOND);
            for n in 0..500 {
                world.dials_in_vain(&who(5000 + n % 100));
                world.wait(SECOND / 100);
            }
            assert_eq!(world.most_within_a_second(), 1);
            // Whoever has a place is still told alone.
            world.dials_in_vain(&next);
            world.dials_in_vain(&who(0));
            assert_eq!(world.most_within_a_second(), 2);
            assert_eq!(count(&world), full);

            // Of all but one the last challenge is too old by now.
            world.wait(limits::CHALLENGE_TIME - 3 * SECOND);
            assert_eq!(world.take(&next), Dial::Taken);
            assert_eq!(count(&world).iter().sum::<usize>(), 2);
        }
    }

    /// About as much as `limits.rs` says.
    #[test]
    fn a_full_table_is_small() {
        let mut world = World::new();
        for n in 0..2 * limits::STRANGERS_COUNTED {
            for _ in 0..=OF_ONE {
                world.dials_in_vain(&local(n));
            }
            world.wait(SECOND / 10);
        }
        let each = &world.dials.local.each;
        assert_eq!(each.len(), limits::STRANGERS_COUNTED);
        // The tree has room for 11 in each piece, and at least 5 are in it.
        let places = each.len() * size_of::<(Whose, Count)>() * 11 / 5;
        let more = each.values().map(|count| {
            let waits = size_of::<SignalEvent>() + "000".len();
            count.dials.bytes() + count.waits.as_ref().map_or(0, |_| waits)
        });
        let held = places + more.sum::<usize>();
        assert!(held < 320 * limits::STRANGERS_COUNTED, "{held} bytes");
    }
}
