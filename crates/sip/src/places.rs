//! Whether a desk phone signs in from two places. Then two phones have one password.
//!
//! A phone keeps the Call-ID of its registrations until it starts again, and counts them up (RFC
//! 3261, 10.2). So it is two phones if one comes back with the Call-ID that it had, and another one
//! has signed somewhere else in between.

use std::{
    cmp::Reverse,
    collections::BTreeMap,
    hash::{DefaultHasher, Hash, Hasher},
    time::Duration,
};

use link::PhoneStatus;
use types::{Where, limits};

/// Where a device has signed lately.
#[derive(Debug, Default)]
pub struct Places {
    /// The last one comes first, and no address comes twice.
    lately: [Option<Place>; 4],
    /// When a phone has come back the last time, to an address that another one had left.
    came_back: Option<Duration>,
    /// Where it came back to then, and where the other phone was, if that was the second time.
    second: Option<[Where; 2]>,
}

#[derive(Debug, Clone, Copy)]
struct Place {
    address: Where,
    /// Of the last sign-in from here. `None`: there were only calls.
    call_id: Option<u64>,
    cseq: u32,
    /// The number of its last `REGISTER` since then that was not signed and got a challenge.
    asked: Option<u32>,
    /// It has the Call-ID of a phone at another address, and is not that phone.
    is_another: bool,
    /// Where another phone has signed since the last sign-in from here.
    other: Option<Where>,
}

impl Places {
    /// The device has signed a request at this address: a sign-in with this Call-ID and this
    /// number, or a call.
    pub fn signed(
        &mut self,
        now: Duration,
        home: Where,
        address: Where,
        sign_in: Option<(&str, u32)>,
    ) {
        let (here, others) = self.at(home, address);
        if let Some((call_id, cseq)) = sign_in {
            here.signs_in(hash(call_id), cseq, others);
        }
        for place in others.iter_mut().flatten() {
            if !place.is_same_phone(here) {
                place.other = Some(address);
            } else if place.other == Some(address) {
                // A call came from here before the first sign-in did.
                place.other = None;
            }
        }
        if sign_in.is_none() {
            return;
        }
        if let Some(other) = here.other.take() {
            let before = self.came_back.replace(now);
            let is_second = before.is_some_and(|before| is_recent(now, before));
            self.second = is_second.then_some([address, other]);
        }
    }

    /// A `REGISTER` from this address has got a challenge.
    pub fn asked(&mut self, address: Where, call_id: &str, cseq: u32) {
        let mut places = self.lately.iter_mut().flatten();
        let is_from_here = |place: &&mut Place| {
            place.address == address && place.call_id == Some(hash(call_id)) && cseq > place.cseq
        };
        if let Some(place) = places.find(is_from_here) {
            place.asked = Some(cseq);
        }
    }

    /// The place with this address, and the others. The home always stays, and of the others the
    /// last ones do.
    fn at(&mut self, home: Where, address: Where) -> (&mut Place, &mut [Option<Place>]) {
        let is_at =
            |place: &Option<Place>, at: Where| place.is_some_and(|place| place.address == at);
        let known = self.lately.iter().position(|place| is_at(place, address));
        let oldest = || self.lately.iter().rposition(|place| !is_at(place, home));
        let slot = known.or_else(oldest);
        if let Some(later) = slot.and_then(|slot| self.lately.get_mut(..=slot)) {
            later.rotate_right(1);
        }
        let [first, others @ ..] = &mut self.lately;
        let here = first.filter(|place| place.address == address);
        (first.insert(here.unwrap_or(Place::new(address))), others)
    }

    /// The other place of a phone that is signed in at this address, and when it was seen last.
    pub fn second(&self, now: Duration, address: Where) -> Option<(Duration, Where)> {
        let (seen, [one, other]) = self.came_back.zip(self.second)?;
        let other = if one == address { other } else { one };
        is_recent(now, seen).then_some((seen, other))
    }
}

fn is_recent(now: Duration, at: Duration) -> bool {
    now.saturating_sub(at) <= limits::SECOND_PLACE_WITHIN
}

impl Place {
    fn new(address: Where) -> Self {
        Self {
            address,
            call_id: None,
            cseq: 0,
            asked: None,
            is_another: false,
            other: None,
        }
    }

    fn is_same_phone(&self, other: &Self) -> bool {
        self.call_id == other.call_id && !self.is_another && !other.is_another
    }

    fn signs_in(&mut self, call_id: u64, cseq: u32, others: &mut [Option<Self>]) {
        let comes_back = self.call_id == Some(call_id);
        if !comes_back {
            *self = Self::new(self.address);
            self.call_id = Some(call_id);
        }
        self.cseq = cseq;
        // Nobody has signed the number of a question, so it can only be the lower one.
        let asked = self.asked.take();
        let first = asked.map_or(cseq, |asked| asked.min(cseq));
        for place in others.iter_mut().flatten() {
            // One phone counts up, wherever it is, and also if it gets a challenge.
            if place.is_same_phone(self) && place.cseq >= first {
                if comes_back {
                    place.is_another = true;
                    self.other = Some(place.address);
                } else {
                    self.is_another = true;
                }
            }
        }
    }
}

/// A Call-ID can be long, and all that matters is whether it is the same.
fn hash(call_id: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    call_id.hash(&mut hasher);
    hasher.finish()
}

/// Writes the second places into the status. If there are too many, each two addresses have one
/// phone in it before any have a second one, and the last ones come first.
pub fn tell(
    phones: &mut [PhoneStatus],
    second: impl Fn(&PhoneStatus) -> Option<(Duration, Where)>,
) {
    let found = phones.iter_mut().filter_map(|phone| {
        let (seen, other) = second(phone)?;
        Some((seen, other, phone))
    });
    let mut found: Vec<_> = found.collect();
    found.sort_by_key(|(seen, ..)| Reverse(*seen));
    let mut counts: BTreeMap<_, usize> = BTreeMap::new();
    let in_turn = found.into_iter().map(|(_, other, phone)| {
        let places = [phone.address.min(other), phone.address.max(other)];
        let count = counts.entry(places).or_default();
        *count += 1;
        (*count, other, phone)
    });
    let mut in_turn: Vec<_> = in_turn.collect();
    // Those with the same number stay as they are.
    in_turn.sort_by_key(|(count, ..)| *count);
    for (_, other, phone) in in_turn.into_iter().take(limits::SECOND_PLACES_TOLD) {
        phone.also_at = Some(other.ip());
    }
}

#[cfg(test)]
mod tests {
    use types::{DeviceId, Timestamp};

    use super::*;

    const HOME: &str = "192.168.1.12";
    const THERE: &str = "192.168.1.99";
    const FURTHER: &str = "192.168.1.98";
    const LAST: &str = "192.168.1.97";
    const MINUTE: Duration = Duration::from_secs(60);
    /// In minutes.
    const DAY: u32 = 24 * 60;
    /// In place of a Call-ID.
    const CALL: &str = "";

    /// In which minute, from where, and with which Call-ID.
    type Signed<'a> = (u32, &'a str, &'a str);

    fn direct(text: &str) -> Where {
        Where::Direct(text.parse().unwrap())
    }

    fn sign(places: &mut Places, (minute, at, call_id): Signed, cseq: u32) {
        let sign_in = Some((call_id, cseq)).filter(|_| call_id != CALL);
        places.signed(minute * MINUTE, direct(HOME), direct(at), sign_in);
    }

    /// The other place of a phone that is there in this minute.
    fn other(places: &Places, minute: u32, at: &str) -> Option<Where> {
        let second = places.second(minute * MINUTE, direct(at));
        second.map(|(_, other)| other)
    }

    /// The other place just after the last of these. The minutes are the numbers of the sign-ins.
    #[track_caller]
    fn check(all: &[Signed], expected: Option<&str>) {
        let mut places = Places::default();
        for signed in all {
            sign(&mut places, *signed, signed.0);
        }
        let (minute, at, _) = all.last().unwrap();
        assert_eq!(other(&places, *minute, at), expected.map(direct), "{all:?}");
    }

    #[test]
    fn phones_that_come_back_twice_within_a_day_are_two() {
        let start = [(0, HOME, "a"), (0, THERE, "b")];
        let then = |more: &[Signed<'static>]| [&start[..], more].concat();
        check(&then(&[(5, HOME, "a")]), None);
        check(&then(&[(5, HOME, "a"), (6, HOME, "a")]), None);
        check(&then(&[(5, HOME, "a"), (7, THERE, "b")]), Some(HOME));
        let and_after = |time| then(&[(5, HOME, "a"), (5 + time, THERE, "b")]);
        check(&and_after(DAY), Some(HOME));
        check(&and_after(DAY + 1), None);
        // Or three.
        check(
            &then(&[(2, FURTHER, "c"), (3, HOME, "a"), (4, THERE, "b")]),
            Some(HOME),
        );
    }

    #[test]
    fn one_phone_on_two_networks_is_one() {
        let ids: Vec<String> = (0..20).map(|n| format!("id{n}")).collect();
        // With one Call-ID, or a new one each time. It calls after it has signed in, or before.
        for (is_new, calls_first) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut signed = Vec::new();
            for (minute, id) in (1..).zip(&ids) {
                let at = if minute % 2 == 0 { HOME } else { THERE };
                let id = if is_new { id } else { &ids[0] };
                let mut both = [(minute, at, &**id), (minute, at, CALL)];
                if calls_first {
                    both.reverse();
                }
                signed.extend(both);
                check(&signed, None);
            }
        }
    }

    #[test]
    fn a_call_counts_like_a_sign_in_with_another_call_id() {
        let mut signed = vec![(0, HOME, "a"), (2, THERE, CALL), (5, HOME, "a")];
        check(&signed, None);
        signed.push((7, THERE, CALL));
        check(&signed, None);
        signed.push((10, HOME, "a"));
        check(&signed, Some(THERE));
    }

    #[test]
    fn it_is_enough_that_one_of_them_keeps_its_call_id() {
        let mut signed = vec![(0, HOME, "a"), (2, THERE, "b"), (5, HOME, "a")];
        signed.push((7, THERE, "c"));
        check(&signed, None);
        // Its own calls in between change nothing.
        signed.extend([(8, HOME, CALL), (10, HOME, "a")]);
        check(&signed, Some(THERE));
    }

    #[test]
    fn one_call_id_that_does_not_count_up_is_two_phones() {
        // At home or there, with the number of the sign-in. Without one it is a call. With "?" it
        // gets a challenge, and small letters are another Call-ID.
        for (all, is_two) in [
            ("H10 T11 H12 T13 H14 T H15", false),
            ("H10 T99 H11 H12", false),
            ("H10 T1 H11 T2 H12", true),
            ("H10 T1 H11 T H12", true),
            ("H10 T99 H11 T100 H12", true),
            ("H10 T99 H11 T H12", true),
            ("H10 T11 H11 T H12", true),
            ("T99 H10 T H11 T H12", true),
            ("H10 T11 H11? H12 T13 H13? H14", true),
            ("H10 T11 H11? H12 T H13? H14", true),
            ("H10 T11 H9? H12 T13 H9? H14", false),
            ("H10 T11 h11? H12 T13 h13? H14", false),
            ("H10 T11 T99? T5 H11? H12 T99? T5 H13? H14", true),
            // It moves, once before it has got a challenge and once after that.
            ("H10 T11? T12 H13? H14 T15? T16 H17? H18", false),
            ("H10 H11? T12? T13 H14? H15 T16? T17 H18? H19", false),
        ] {
            let mut places = Places::default();
            for word in all.split(' ') {
                let (at, cseq) = word.split_at(1);
                let id = if at < "a" { "a" } else { "b" };
                let at = if matches!(at, "H" | "h") { HOME } else { THERE };
                if let Some(cseq) = cseq.strip_suffix('?') {
                    places.asked(direct(at), id, cseq.parse().unwrap());
                    continue;
                }
                let call_id = if cseq.is_empty() { CALL } else { id };
                sign(&mut places, (1, at, call_id), cseq.parse().unwrap_or(0));
            }
            let expected = is_two.then(|| direct(THERE));
            assert_eq!(other(&places, 1, HOME), expected, "{all}");
        }
    }

    #[test]
    fn the_home_and_the_last_three_others_are_remembered() {
        let mut signed = vec![(0, HOME, "a")];
        let others = [THERE, FURTHER, LAST, "192.168.1.96", "192.168.1.95"];
        for minute in [1, 10] {
            signed.extend(others.map(|at| (minute, at, CALL)));
            signed.push((minute + 1, HOME, "a"));
        }
        check(&signed, Some(others[4]));
        // It is somewhere else, and has been at home before.
        let mut signed = vec![(0, HOME, "a"), (1, THERE, "a")];
        for minute in [2, 10] {
            signed.extend([FURTHER, LAST].map(|at| (minute, at, CALL)));
            signed.push((minute + 1, THERE, "a"));
        }
        check(&signed, Some(LAST));
    }

    #[test]
    fn a_second_place_is_told_for_a_day() {
        let mut places = Places::default();
        let all = [
            (0, HOME, "a"),
            (2, THERE, "b"),
            (5, HOME, "a"),
            (7, THERE, "b"),
        ];
        for signed in all {
            sign(&mut places, signed, signed.0);
        }
        assert_eq!(other(&places, 7 + DAY, THERE), Some(direct(HOME)));
        assert_eq!(other(&places, 8 + DAY, THERE), None);
        // It comes back once more. The other place is always the one where it is not.
        sign(&mut places, (20, HOME, "a"), 20);
        assert_eq!(other(&places, 20 + DAY, HOME), Some(direct(THERE)));
        assert_eq!(other(&places, 20 + DAY, THERE), Some(direct(HOME)));
        assert_eq!(other(&places, 21 + DAY, HOME), None);
        // After that it begins again.
        sign(&mut places, (30 + DAY, THERE, "b"), 30);
        assert_eq!(other(&places, 30 + DAY, THERE), None);
        sign(&mut places, (31 + DAY, HOME, "a"), 31);
        assert_eq!(other(&places, 31 + DAY, HOME), Some(direct(THERE)));
    }

    /// Gives which of these phones have a second place in the status. Each is signed in at the
    /// first address, and was seen at the other one a second after the phone before it.
    fn told(phones: &[(&str, &str)]) -> Vec<usize> {
        let id = |n: usize| DeviceId::parse(&format!("d{n:016x}")).unwrap();
        let status = |(n, (here, _)): (usize, &(&str, &str))| PhoneStatus {
            device: id(n),
            address: direct(here),
            also_at: None,
            since: Timestamp::UNIX_EPOCH,
            model: None,
            replies: None,
        };
        let mut all: Vec<PhoneStatus> = phones.iter().enumerate().map(status).collect();
        tell(&mut all, |phone| {
            let n = (0..phones.len()).find(|n| id(*n) == phone.device)?;
            let seen = Duration::from_secs(u64::try_from(n).unwrap());
            Some((seen, direct(phones[n].1)))
        });
        let mut told = Vec::new();
        for (n, (phone, (_, other))) in all.iter().zip(phones).enumerate() {
            if let Some(also_at) = phone.also_at {
                assert_eq!(also_at, direct(other).ip());
                told.push(n);
            }
        }
        told
    }

    #[test]
    fn each_two_addresses_have_one_phone_before_any_have_a_second_one() {
        let most = limits::SECOND_PLACES_TOLD;
        for first in [1, most / 2, most] {
            let mut phones = [(HOME, FURTHER)].repeat(first);
            // Whichever of the two they are at now.
            phones.extend([(HOME, THERE), (THERE, HOME)].repeat(most));
            let few: Vec<usize> = (0..most).collect();
            assert_eq!(told(&phones[..most]), few);
            let told_first = first.min(most / 2);
            let mut expected: Vec<usize> = (first - told_first..first).collect();
            expected.extend(phones.len() - (most - told_first)..phones.len());
            assert_eq!(told(&phones), expected, "{first}");
        }
    }
}
