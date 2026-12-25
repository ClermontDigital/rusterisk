//! How often somebody can call for help within a second, and what the exchange hears of the calls
//! that nobody takes.
//!
//! A device counts at its home, and once more at all its other addresses together. Everybody else
//! is a stranger, and counts alone and with all others who have come the same way. A part of what
//! all of these have together is only for those who have not called lately. The first so many
//! strangers have a place of their own. One more counts only with all others then, and nobody loses
//! a call because there is no place.

use std::{collections::BTreeMap, time::Duration};

use types::{SignalEvent, limits};

use crate::{
    answers::{Answer, Used},
    pace::Pace,
    whose::Whose,
};

#[derive(Debug, Default)]
pub struct Dials {
    devices: BTreeMap<Whose, Count>,
    local: Strangers,
    over_tls: Strangers,
    /// Nothing that waits can be told before this.
    next: Option<Duration>,
    #[cfg(test)]
    pub breaks: bool,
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
    /// Only for a stranger alone. What a device has answered, `auth` knows.
    used: Used,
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
    /// A stranger has used this answer before. It does not count as a call.
    Again,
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
    /// Somebody calls for help, and has signed the call or at least answered a challenge. The answer
    /// is only for a stranger.
    pub fn take(&mut self, now: Duration, whose: &Whose, answer: Option<Answer>) -> Dial {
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
            Whose::Local(_) => self.local.take(now, whose, answer),
            Whose::Tls(_) => self.over_tls.take(now, whose, answer),
        }
    }

    /// The exchange hears of it at once, or within a second together with others.
    pub fn in_vain(&mut self, now: Duration, call: InVain, out: &mut Vec<SignalEvent>) {
        #[cfg(test)]
        assert!(!self.breaks, "a call in vain that breaks");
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

    /// The exchange had no room for this one, so it hears of it a second later. `event` is
    /// `SignalEvent::InVain`.
    pub fn not_heard(&mut self, now: Duration, whose: Whose, event: SignalEvent) {
        let count = match whose {
            Whose::Home(_) | Whose::Elsewhere(_) => self.devices.entry(whose).or_default(),
            Whose::Local(_) => self.local.count_of(&whose),
            Whose::Tls(_) => self.over_tls.count_of(&whose),
        };
        count.keep(now, event, &mut self.next);
    }

    /// The exchange hears of everything that waits, at once.
    pub fn tell_all(&mut self, now: Duration, out: &mut Vec<SignalEvent>) {
        self.next = None;
        let strangers = [&mut self.local, &mut self.over_tls].into_iter();
        let strangers = strangers.flat_map(|it| it.each.values_mut().chain([&mut it.all]));
        for count in self.devices.values_mut().chain(strangers) {
            if let Some(event) = count.waits.take() {
                count.told_at = Some(now);
                out.push(*event);
            }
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
    /// All are asked first. So whoever is refused alone uses up nothing of the others. Without a
    /// place, nobody knows of an earlier call or whether an answer was used, and the call goes on.
    fn take(&mut self, now: Duration, whose: &Whose, answer: Option<Answer>) -> Dial {
        const MOST: usize = limits::EMERGENCY_DIALS_PER_SECOND;
        const MOST_OF_KNOWN: usize = limits::DIALS_PER_SECOND_OF_KNOWN_STRANGERS;
        let all = &mut self.all.dials;
        let has_room = all.has_room(now, MOST_OF_KNOWN)
            || (all.has_room(now, MOST) && self.is_new(now, whose));
        if !has_room {
            return Dial::TooManyOfAll;
        }
        if let Some(count) = self.place(now, whose) {
            if answer.is_some_and(|answer| !count.used.take(answer)) {
                return Dial::Again;
            }
            if !count.take(now, limits::DIALS_PER_SECOND_OF_STRANGER) {
                return Dial::TooMany;
            }
        }
        self.all.take(now, MOST);
        Dial::Taken
    }

    /// Whether this one has had no call lately.
    fn is_new(&self, now: Duration, whose: &Whose) -> bool {
        let last = self.each.get(whose).map(|count| count.last);
        last.is_none_or(|last| last.saturating_add(limits::STRANGER_IS_NEW_AFTER) <= now)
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

    /// Whoever has no place counts only with all others.
    fn count_of(&mut self, whose: &Whose) -> &mut Count {
        match self.each.get_mut(whose) {
            Some(count) => count,
            None => &mut self.all,
        }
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
        match &mut self.waits {
            Some(first) => first.add(event),
            None => self.waits = Some(Box::new(event)),
        }
    }

    /// Lets it wait for a second, or until what waits already is told.
    fn keep(&mut self, now: Duration, event: SignalEvent, next: &mut Option<Duration>) {
        self.add(event);
        let is_over = |at: Duration| at.saturating_add(limits::IN_VAIN_EVERY) <= now;
        if self.told_at.is_none_or(is_over) {
            self.told_at = Some(now);
        }
        // It gives nothing, because the last attempt was less than a second ago.
        self.let_go(now, next);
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
    const OF_KNOWN: usize = limits::DIALS_PER_SECOND_OF_KNOWN_STRANGERS;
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

    /// What it says about the call does not matter here.
    fn event(count: u32) -> SignalEvent {
        SignalEvent::InVain {
            record: RecordId::generate(&mut Repeatable::new(1)),
            from: Caller::Stranger(WayIn::LocalNetwork),
            address: IpAddr::from([192, 168, 1, 11]),
            is_at_home: false,
            dialled: Dialled::parse("000").unwrap(),
            count,
        }
    }

    /// Dials, and the exchange that hears of them.
    struct World {
        dials: Dials,
        now: Duration,
        /// How many answers there have been.
        answers: u64,
        refused: u32,
        /// When it was, and for how many calls it stands.
        heard: Vec<(Duration, u32)>,
    }

    impl World {
        fn new() -> Self {
            Self {
                dials: Dials::default(),
                now: 1000 * SECOND,
                answers: 0,
                refused: 0,
                heard: Vec::new(),
            }
        }

        /// Each call answers a challenge of its own.
        fn take(&mut self, whose: &Whose) -> Dial {
            self.answers += 1;
            self.answers_with(whose, self.answers, 1)
        }

        fn answers_with(&mut self, whose: &Whose, challenge: u64, count: u32) -> Dial {
            let is_stranger = matches!(whose, Whose::Local(_) | Whose::Tls(_));
            let answer = is_stranger.then_some(Answer { challenge, count });
            self.dials.take(self.now, whose, answer)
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
            let (whose, event) = (whose.clone(), event(1));
            self.refused += 1;
            self.act(|dials, now, out| dials.in_vain(now, InVain { whose, dial, event }, out));
        }

        /// The exchange had no room for this one, which stands for so many.
        fn is_not_heard(&mut self, whose: &Whose, count: u32) {
            let whose = whose.clone();
            self.act(|dials, now, _| dials.not_heard(now, whose, event(count)));
        }

        /// These limits have let it through, and then it got lost.
        fn is_lost(&mut self, whose: &Whose) {
            self.take(whose);
            self.refused += 1;
            self.is_not_heard(whose, 1);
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
            for second in 0..2 {
                // Others than in the second before.
                let who = |n: usize| who(1000 * second + n);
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
    fn whoever_has_not_called_lately_gets_through_beside_those_who_have() {
        for who in WAYS {
            let mut world = World::new();
            let mut taken = 0;
            // As often as each of them may, for a minute.
            for half_second in 0..120 {
                for n in 0..OF_KNOWN {
                    let dial = world.take(&who(n));
                    assert!(matches!(dial, Dial::Taken | Dial::TooManyOfAll), "{dial:?}");
                    taken += usize::from(dial == Dial::Taken);
                }
                let newcomer = who(1000 + half_second);
                assert_eq!(world.take(&newcomer), Dial::Taken, "{half_second}");
                world.wait(SECOND / 2);
            }
            // They still have a part of it.
            assert!(taken >= 60 * (OF_KNOWN - 2), "{taken}");
        }
    }

    #[test]
    fn all_strangers_together_get_no_more_than_twenty_calls_in_a_second() {
        for who in WAYS {
            let mut world = World::new();
            for n in 0..OF_ALL {
                assert_eq!(world.take(&who(n)), Dial::Taken, "{n}");
            }
            // This one is refused because of the others, again and again.
            let late = who(OF_ALL);
            for _ in 0..3 {
                assert_eq!(world.take(&late), Dial::TooManyOfAll);
            }
            world.wait(SECOND);
            for n in 0..OF_KNOWN {
                assert_eq!(world.take(&who(n)), Dial::Taken, "{n}");
            }
            assert_eq!(world.take(&who(OF_KNOWN)), Dial::TooManyOfAll);
            // So it is as new as before.
            assert_eq!(world.take(&late), Dial::Taken);
            assert_eq!(world.take(&late), Dial::TooManyOfAll);
        }
    }

    #[test]
    fn a_stranger_is_new_again_after_half_a_minute_without_a_call() {
        for who in WAYS {
            for (after, expected) in [
                (
                    limits::STRANGER_IS_NEW_AFTER - SECOND / 10,
                    Dial::TooManyOfAll,
                ),
                (limits::STRANGER_IS_NEW_AFTER, Dial::Taken),
            ] {
                let mut world = World::new();
                assert_eq!(world.answers_with(&who(0), 7, 1), Dial::Taken);
                world.wait(after - SECOND / 2);
                // This is no call.
                assert_eq!(world.answers_with(&who(0), 7, 1), Dial::Again);
                world.wait(SECOND / 2);
                for n in 1..=OF_KNOWN {
                    assert_eq!(world.take(&who(n)), Dial::Taken, "{n}");
                }
                assert_eq!(world.take(&who(0)), expected, "{after:?}");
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
    fn what_the_exchange_had_no_room_for_is_told_a_second_later() {
        for whose in [
            Whose::Home(id(1)),
            Whose::Elsewhere(id(1)),
            local(1),
            over_tls(1),
        ] {
            let mut world = World::new();
            let start = world.now;
            // More of them do not put it off.
            for _ in 0..3 {
                world.is_lost(&whose);
                assert_eq!(world.heard, []);
                world.wait(SECOND / 4);
            }
            // Somebody else's is not a number in it.
            world.is_lost(&Whose::Home(id(2)));
            world.wait(SECOND / 4);
            let first = (start + SECOND, 3);
            assert_eq!(world.heard, [first], "{whose:?}");
            // There is still no room.
            world.is_not_heard(&whose, 3);
            world.wait(10 * SECOND);
            let other = (start + 7 * SECOND / 4, 1);
            let again = (start + 2 * SECOND, 3);
            assert_eq!(world.heard, [first, other, again], "{whose:?}");
            // A long time after the last one.
            world.is_lost(&whose);
            let last = (world.now + SECOND, 1);
            world.wait(10 * SECOND);
            assert_eq!(world.heard, [first, other, again, last], "{whose:?}");
        }
    }

    #[test]
    fn two_strangers_whose_calls_got_lost_are_two() {
        for who in WAYS {
            let mut world = World::new();
            for n in [1, 2, 1] {
                world.is_lost(&who(n));
            }
            world.wait(SECOND);
            let at = world.now;
            assert_eq!(world.heard, [(at, 2), (at, 1)]);
        }
    }

    #[test]
    fn everything_that_waits_can_be_told_at_once() {
        let mut world = World::new();
        let devices = [Whose::Home(id(1)), Whose::Elsewhere(id(1))];
        for whose in devices.into_iter().chain([local(1), over_tls(1)]) {
            for _ in 0..3 {
                world.dials_in_vain(&whose);
            }
        }
        // Those without a place, on both ways in.
        for who in WAYS {
            for _ in 0..3 {
                world.in_vain(&who(2), Dial::TooManyOfAll);
            }
        }
        // The first of each is told already.
        let now = world.now;
        assert_eq!(world.heard, [(now, 1); 6]);
        world.heard.clear();
        world.act(Dials::tell_all);
        assert_eq!(world.heard, [(now, 2); 6]);
        assert_eq!(world.dials.next_due(), None);
        world.act(Dials::tell_all);
        world.wait(10 * SECOND);
        assert_eq!(world.heard.len(), 6);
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

    #[test]
    fn an_answer_is_good_for_one_call_of_a_stranger() {
        for who in WAYS {
            let mut world = World::new();
            assert_eq!(world.answers_with(&who(1), 7, 1), Dial::Taken);
            for _ in 0..50 {
                assert_eq!(world.answers_with(&who(1), 7, 1), Dial::Again);
            }
            // None of these was a call.
            assert_eq!(world.answers_with(&who(1), 7, 2), Dial::Taken);
            assert_eq!(world.answers_with(&who(1), 7, 3), Dial::TooMany);
            for n in 2..=OF_ALL - OF_ONE + 1 {
                assert_eq!(world.answers_with(&who(n), 7, 1), Dial::Taken, "{n}");
            }
            // It is still good for whoever has to wait for all others.
            assert_eq!(world.answers_with(&who(1), 8, 1), Dial::TooManyOfAll);
            // As long as the challenge can be answered.
            world.wait(limits::CHALLENGE_TIME - SECOND);
            assert_eq!(world.answers_with(&who(1), 7, 3), Dial::Again);
            assert_eq!(world.answers_with(&who(1), 8, 1), Dial::Taken);
        }
    }

    #[test]
    fn without_a_place_nobody_asks_whether_an_answer_was_used() {
        let mut world = World::new();
        for n in 0..limits::STRANGERS_COUNTED {
            world.take(&local(n));
            world.wait(SECOND / 10);
        }
        world.wait(SECOND);
        for _ in 0..2 {
            assert_eq!(world.answers_with(&local(5000), 7, 1), Dial::Taken);
        }
        assert_eq!(world.answers_with(&local(0), 1, 1), Dial::Again);
    }

    /// About as much as `limits.rs` says.
    #[test]
    fn a_full_table_is_small() {
        let mut world = World::new();
        for n in 0..limits::STRANGERS_COUNTED + 100 {
            let whose = local(n);
            for _ in 0..=limits::CHALLENGES_PER_DEVICE {
                let dial = world.take(&whose);
                // Or its answer would not be looked at, and the place would not be full.
                let is_looked_at = dial != Dial::TooManyOfAll;
                assert!(is_looked_at || n >= limits::STRANGERS_COUNTED, "{n}");
                world.in_vain(&whose, dial);
            }
            world.wait(SECOND / 4);
        }
        let each = &world.dials.local.each;
        assert_eq!(each.len(), limits::STRANGERS_COUNTED);
        // The tree has room for 11 in each piece, and at least 5 are in it.
        let places = each.len() * size_of::<(Whose, Count)>() * 11 / 5;
        let more = each.values().map(|count| {
            let waits = size_of::<SignalEvent>() + "000".len();
            count.dials.bytes() + count.used.bytes() + count.waits.as_ref().map_or(0, |_| waits)
        });
        let held = places + more.sum::<usize>();
        assert!(held < 540 * limits::STRANGERS_COUNTED, "{held} bytes");
    }
}
