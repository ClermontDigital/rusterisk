//! Room for calls for help on lines that are full of ordinary calls.

use super::{
    emergency::{HELP, play, urgent},
    lines::{called, line, site_with_lines, tries},
    *,
};

const ONE: TrunkId = TrunkId(1);
const TWO: TrunkId = TrunkId(2);

/// The ordinary calls that end in there, by the number of the caller's leg, and why.
fn ends(out: &[Output]) -> Vec<(u64, Cause)> {
    let ends = out.iter().filter_map(|output| match output {
        Output::Signal(SignalOrder::End { leg, why }) => {
            let is_one = leg.maker == Maker::Signalling && leg.lane == Lane::Ordinary;
            is_one.then_some((leg.n, *why))
        }
        _ => None,
    });
    ends.collect()
}

impl Bench {
    /// So many lines, and as many phones as anybody needs. The first line can have `most` calls, and
    /// has `count`, in which two talk. Their callers have the numbers from 1001 on.
    fn busy(lines: u32, most: u16, count: u64) -> Self {
        let mut site = site_with_lines(lines);
        let crowd = CROWD.map(|number| extension(number, PHONES_OF_EACH));
        site.extensions.extend(crowd);
        site.trunks[0].calls = most;
        let mut bench = Self::with_a_crowd();
        assert_eq!(bench.handle(Input::Site(Arc::new(site))), []);
        for n in 1..=count {
            bench.ordinary(n + 1000);
        }
        bench
    }

    /// Somebody talks on the first line. No ordinary call goes out yet, so this begins as one
    /// between two phones.
    fn ordinary(&mut self, n: u64) {
        let caller = theirs(n);
        self.call_from(caller, someone(n - 1000), "102");
        let phone = self.exchange.legs.keys().copied();
        let phone = phone.filter(|leg| leg.maker == Maker::Exchange && leg.lane == Lane::Ordinary);
        let phone = phone.max_by_key(|leg| leg.n).unwrap();
        self.ours(phone, U0);
        self.answer(phone);
        assert_eq!(self.ours(caller, T0).len(), 2);
        let known = self.exchange.legs.get_mut(&phone).unwrap();
        known.line = Some(ONE);
        let call = self.exchange.calls.get_mut(&known.call).unwrap();
        call.put_on_line(ONE);
    }

    fn ordinary_calls(&self) -> usize {
        self.exchange.calls.len()
    }

    fn has_room(&self, trunk: TrunkId) -> bool {
        self.exchange.has_room(self.now, trunk)
    }

    /// The leg of the line that is tried for this caller.
    pub fn line_of(&self, caller: LegId) -> LegId {
        let call = self.exchange.legs[&caller].call;
        let legs = self.exchange.legs.iter();
        let legs = legs.filter(|(leg, known)| known.call == call && **leg != caller);
        *legs.map(|(leg, _)| leg).max().unwrap()
    }

    pub fn milliseconds(&mut self, count: u64) -> Vec<Output> {
        self.now += Duration::from_millis(count);
        self.wait(0)
    }

    /// Whether a line is tried for this caller.
    pub fn is_tried(&self, caller: LegId) -> bool {
        let help = |known: &Known| self.exchange.help[&known.call].parties().count() > 1;
        self.exchange.legs.get(&caller).is_some_and(help)
    }

    /// Somebody dials 000, and the first line goes by what its provider allows. If there is no room,
    /// it refuses. Says which ordinary calls have ended, and whether it rings.
    fn dials(&mut self, n: u64, from: &Caller, allowed: usize) -> (Vec<(u64, Cause)>, bool) {
        let leg = urgent(n);
        let mut ended = ends(&self.call_from(leg, from.clone(), "000"));
        loop {
            if !self.is_tried(leg) {
                self.milliseconds(500);
            }
            if !self.is_tried(leg) {
                return (ended, false);
            }
            let line = self.line_of(leg);
            assert_eq!(called(&self.ours(line, U0)), [1]);
            let others = self.exchange.calls_on(ONE).count() - 1;
            if others < allowed {
                self.signal(rings(line));
                return (ended, true);
            }
            ended.extend(ends(&self.refuses(line, 486)));
        }
    }

    /// The call for help is over, and so many ordinary ones go on.
    fn ends_with_others(&mut self, count: usize) {
        assert_eq!(ends(&self.gone(HELP, Gone::HungUp)), []);
        assert!(self.exchange.help.is_empty());
        assert_eq!(self.ordinary_calls(), count);
    }
}

/// The right address comes before somebody else's call. So the line of another office stays quiet,
/// and the provider hears of the end before it hears of the new call.
#[test]
fn room_is_made_on_the_own_line_and_no_other_office_rings() {
    let mut bench = Bench::busy(2, 3, 3);
    let mut site = Site::clone(&bench.exchange.site);
    site.trunks[1].office = OfficeId(2);
    bench.handle(Input::Site(Arc::new(site)));

    let caller = || Caller::Device(device("101", 1));
    let out = bench.call_from(HELP, caller(), "000");
    let first = line(4);
    assert!(out[2..].starts_with(&tries(first, HELP)), "{out:?}");
    // The newest one, on both sides and in the record.
    let (phone, other) = (theirs(1003), ours(3));
    let why = Cause::MadeRoom;
    let over = [end(phone, why), close(phone), end(other, why), close(other)];
    assert_eq!(out[4..8], over);
    let [Output::Journal(Store::Calls, entry)] = &out[8..] else {
        panic!("{out:?}");
    };
    let Entry::Ended { record, why, .. } = entry else {
        panic!("{entry:?}");
    };
    assert_eq!((*record, *why), (record_of(phone), Cause::MadeRoom));
    assert_eq!(called(&bench.ours(first, U0)), [1]);

    // The provider has not seen the end yet.
    for next in [line(5), line(6)] {
        assert_eq!(
            bench.refuses(line(next.n - 1), 486),
            [close(line(next.n - 1))]
        );
        assert_eq!(bench.milliseconds(499), []);
        assert_eq!(bench.milliseconds(1), tries(next, HELP));
        assert_eq!(called(&bench.ours(next, U0)), [1]);
    }
    bench.takes(line(6));
    assert_eq!(bench.ordinary_calls(), 2);
    assert_eq!(bench.exchange.calls_on(ONE).count(), 3);
    assert_eq!(bench.exchange.calls_on(TWO).count(), 0);
}

#[test]
fn as_long_as_another_own_line_has_room_nobodys_call_ends() {
    let mut bench = Bench::busy(2, 3, 3);
    let out = bench.call_from(HELP, Caller::Device(device("101", 1)), "000");
    assert!(out.ends_with(&tries(line(4), HELP)), "{out:?}");
    assert_eq!(called(&bench.ours(line(4), U0)), [2]);
    bench.takes(line(4));
    bench.ends_with_others(3);
}

/// Once because the line is full by our count, and once because its provider allows fewer calls than
/// the site says. Each time one of the ten ends, and no other one gets the place back.
#[test]
fn whoever_dials_again_and_again_ends_one_call() {
    for most in [10, 20] {
        let mut bench = Bench::busy(1, most, 10);
        let caller = Caller::Device(device("101", 1));
        let mut ended = Vec::new();
        for n in 1..=100 {
            let (ends, rings) = bench.dials(n, &caller, 10);
            assert!(rings, "{most}: call {n}");
            ended.extend(ends);
            // Whoever dials more often than every 11 seconds has to wait. What was guessed after
            // the first call holds for ten minutes after it, and our own count for as long as
            // anybody dials.
            let has_room = most > 10 && 11 * (n - 1) >= limits::ROOM_KEPT.as_secs();
            assert_eq!(bench.has_room(ONE), has_room, "{most}: call {n}");
            bench.gone(urgent(n), Gone::Cancelled);
            assert_eq!(bench.has_room(ONE), has_room, "{most}: call {n}");
            bench.wait(11);
        }
        assert_eq!(ended, [(1010, Cause::MadeRoom)], "{most}");
        assert_eq!(bench.ordinary_calls(), 9);
    }
}

/// Then it is open for everybody again.
#[test]
fn the_place_stays_closed_until_ten_minutes_after_the_last_call_for_help() {
    let kept = limits::ROOM_KEPT.as_secs();
    let caller = Caller::Device(device("101", 1));
    let mut bench = Bench::busy(1, 3, 3);
    assert_eq!(bench.dials(1, &caller, 3).0.len(), 1);
    // As long as it takes.
    bench.wait(2 * kept);
    assert!(!bench.has_room(ONE));
    bench.gone(urgent(1), Gone::HungUp);
    bench.wait(kept - 1);
    assert!(!bench.has_room(ONE));
    // The next one takes it, and nobody else's call ends.
    assert_eq!(bench.dials(2, &caller, 3), (vec![], true));
    bench.gone(urgent(2), Gone::HungUp);
    bench.wait(kept - 1);
    assert!(!bench.has_room(ONE));
    bench.wait(1);
    assert!(bench.has_room(ONE));
    bench.ordinary(1004);
    assert!(!bench.has_room(ONE));
    assert_eq!(bench.dials(3, &caller, 3).0, [(1004, Cause::MadeRoom)]);

    // One that is gone from the site keeps nothing.
    bench.gone(urgent(3), Gone::HungUp);
    let site = Arc::clone(&bench.exchange.site);
    let mut without = Site::clone(&site);
    without.trunks.clear();
    without.emergency.clear();
    bench.handle(Input::Site(Arc::new(without)));
    bench.handle(Input::Site(site));
    assert!(bench.has_room(ONE));
}

/// The line is to be tried once more in a moment, and then there is none. Whoever has called hears
/// so when that would have been, and not when nobody has been called for two minutes.
#[test]
fn if_the_last_line_goes_between_two_tries_the_caller_hears_so() {
    for (kind, says) in [
        (DeviceKind::Desk, play(HELP)),
        (DeviceKind::App, end(HELP, Cause::NoTrunk)),
    ] {
        for goes_first in [false, true] {
            for rings_elsewhere in [false, true] {
                let mut bench = Bench::busy(2, 3, 3);
                let mut site = Site::clone(&bench.exchange.site);
                site.extensions[0].devices[0].kind = kind;
                // Without a second line in the office, room is made on the first one.
                site.trunks[1].office = OfficeId(2);
                bench.handle(Input::Site(Arc::new(site.clone())));
                site.trunks.clear();
                site.emergency.clear();

                bench.call_from(HELP, Caller::Device(device("101", 1)), "000");
                let first = bench.line_of(HELP);
                bench.ours(first, U0);
                let mut other = None;
                if rings_elsewhere {
                    bench.wait(4);
                    let line = bench.line_of(HELP);
                    assert_eq!(called(&bench.ours(line, U0)), [2]);
                    bench.signal(rings(line));
                    other = Some(line);
                }
                if goes_first {
                    bench.handle(Input::Site(Arc::new(site.clone())));
                }
                assert_eq!(bench.refuses(first, 486), [close(first)]);
                if !goes_first {
                    let out = bench.handle(Input::Site(Arc::new(site)));
                    assert!(!out.contains(&says), "{out:?}");
                }
                if let Some(line) = other {
                    let out = bench.refuses(line, 480);
                    assert_eq!(out[0], close(line));
                    assert!(!out.contains(&says), "{out:?}");
                }
                assert!(!bench.milliseconds(499).contains(&says));
                let out = bench.milliseconds(1);
                assert!(out.contains(&says), "{kind:?} {goes_first}: {out:?}");
            }
        }
    }
}

#[test]
fn a_place_in_use_counts_once() {
    let mut bench = Bench::busy(1, 3, 3);
    bench.dials(1, &Caller::Device(device("101", 1)), 3);
    assert!(!bench.has_room(ONE));
    bench.gone(theirs(1001), Gone::HungUp);
    assert!(bench.has_room(ONE));
}

/// Also if the site has allowed fewer calls since.
#[test]
fn whoever_takes_the_place_ends_nobodys_call() {
    let caller = Caller::Device(device("101", 1));
    let mut bench = Bench::busy(1, 3, 3);
    bench.dials(1, &caller, 3);
    bench.gone(urgent(1), Gone::HungUp);
    let mut site = Site::clone(&bench.exchange.site);
    site.trunks[0].calls = 2;
    bench.handle(Input::Site(Arc::new(site)));
    assert_eq!(bench.dials(2, &caller, 3), (vec![], true));
}

/// The two talk on without us, and the line has their call as long as they do.
#[test]
fn a_call_that_has_broken_keeps_its_place() {
    let kept = limits::ROOM_KEPT.as_secs();
    let mut bench = Bench::busy(1, 3, 3);
    bench.dials(1, &Caller::Device(device("101", 1)), 3);
    let line = bench.line_of(HELP);
    bench.takes(line);
    bench.exchange.fuse = Some(0);
    bench.signal(rings(line));
    assert_eq!(bench.exchange.pairs.len(), 1);
    bench.wait(2 * kept);
    assert!(!bench.has_room(ONE));
    bench.gone(line, Gone::HungUp);
    bench.wait(kept - 1);
    assert!(!bench.has_room(ONE));
    bench.wait(1);
    assert!(bench.has_room(ONE));
}

/// Or else, with a provider that refuses everything, each phone that dials would end another call.
#[test]
fn a_guess_ends_one_call_in_ten_minutes_whoever_dials() {
    let mut bench = Bench::busy(1, 11, 10);
    let mut ended = Vec::new();
    let phones = [("101", 1), ("103", 1), ("103", 2), ("911", 1)];
    for (n, (extension, phone)) in (1..).zip(phones) {
        let from = Caller::Device(device(extension, phone));
        let (ends, rings) = bench.dials(n, &from, 0);
        assert!(!rings);
        ended.extend(ends);
    }
    assert_eq!(ended, [(1010, Cause::MadeRoom)]);
    for n in 1..=4 {
        bench.gone(urgent(n), Gone::HungUp);
    }
    bench.wait(limits::ROOM_GUESSED_EVERY.as_secs());
    let from = Caller::Device(device("101", 1));
    assert_eq!(bench.dials(5, &from, 0).0, [(1009, Cause::MadeRoom)]);
}

/// If it does not, the line refuses for some other reason, and nobody else has to do without a place
/// for that. It can still ring in a later round.
#[test]
fn a_guess_closes_a_place_only_if_the_line_rings_then() {
    let kept = limits::ROOM_KEPT.as_secs();
    let mut bench = Bench::busy(1, 10, 1);
    bench.call_from(HELP, Caller::Device(device("101", 1)), "000");
    let mut ended = Vec::new();
    for n in 0..=limits::ROOM_TRIES {
        assert_eq!(bench.has_room(ONE), n == 0, "{n}");
        if !bench.is_tried(HELP) {
            bench.milliseconds(500);
        }
        assert_eq!(bench.has_room(ONE), n == 0, "{n}");
        let line = bench.line_of(HELP);
        assert_eq!(called(&bench.ours(line, U0)), [1]);
        ended.extend(ends(&bench.refuses(line, 486)));
    }
    assert_eq!(ended, [(1001, Cause::MadeRoom)]);
    assert!(bench.has_room(ONE));

    bench.ours(HELP, T0);
    bench.ready(HELP);
    for _ in 0..60 {
        assert!(bench.has_room(ONE));
        if bench.is_tried(HELP) {
            break;
        }
        bench.milliseconds(500);
    }
    let line = bench.line_of(HELP);
    assert_eq!(called(&bench.ours(line, U0)), [1]);
    bench.signal(rings(line));
    assert!(!bench.has_room(ONE));
    bench.gone(HELP, Gone::HungUp);
    bench.wait(kept - 1);
    assert!(!bench.has_room(ONE));
    bench.wait(1);
    assert!(bench.has_room(ONE));
}

/// Or else it would hold for as long as anybody dials now and then.
#[test]
fn a_guess_holds_for_ten_minutes_after_the_call_that_has_made_it() {
    let mut bench = Bench::busy(1, 10, 3);
    let from = Caller::Device(device("101", 1));
    let ended = vec![(1003, Cause::MadeRoom)];
    assert_eq!(bench.dials(1, &from, 3), (ended, true));
    bench.gone(urgent(1), Gone::HungUp);
    for n in 2..=13 {
        bench.wait(5 * 60);
        assert_eq!(bench.has_room(ONE), n > 2, "{n}");
        assert_eq!(bench.dials(n, &STRANGER, 10), (vec![], true), "{n}");
        bench.gone(urgent(n), Gone::HungUp);
    }
}

/// It was full by our own count, so that says nothing about how many calls the provider allows.
#[test]
fn a_full_line_that_can_have_more_calls_now_has_room() {
    let mut bench = Bench::busy(1, 3, 3);
    bench.dials(1, &Caller::Device(device("101", 1)), 3);
    bench.gone(HELP, Gone::HungUp);
    assert!(!bench.has_room(ONE));
    let mut site = Site::clone(&bench.exchange.site);
    site.trunks[0].calls = 4;
    bench.handle(Input::Site(Arc::new(site)));
    assert!(bench.has_room(ONE));
}

/// A few short calls would close the whole line otherwise.
#[test]
fn of_several_calls_for_help_at_once_one_empty_place_stays_closed() {
    let mut bench = Bench::busy(1, 4, 4);
    let phones = [("101", 1), ("103", 1), ("103", 2), ("911", 1)];
    for (n, (extension, phone)) in (1..).zip(phones) {
        let from = Caller::Device(device(extension, phone));
        let ended = vec![(1005 - n, Cause::MadeRoom)];
        assert_eq!(bench.dials(n, &from, 4), (ended, true));
        assert!(!bench.has_room(ONE));
    }
    for n in 1..=4 {
        bench.gone(urgent(n), Gone::HungUp);
    }
    for n in 1005..=1007 {
        assert!(bench.has_room(ONE), "{n}");
        bench.ordinary(n);
    }
    assert!(!bench.has_room(ONE));
}

/// Neither the place that waits for the next try nor the one that is empty since a moment ago.
#[test]
fn between_two_tries_a_place_is_closed() {
    let mut bench = Bench::busy(1, 2, 2);
    let out = bench.call_from(HELP, Caller::Device(device("101", 1)), "000");
    assert_eq!(ends(&out), [(1002, Cause::MadeRoom)]);
    let line = bench.line_of(HELP);
    bench.ours(line, U0);
    let other = Caller::Device(device("103", 1));
    let ended = vec![(1001, Cause::MadeRoom)];
    assert_eq!(bench.dials(2, &other, 2), (ended, true));
    bench.refuses(line, 486);
    bench.gone(urgent(2), Gone::HungUp);
    assert_eq!(bench.exchange.calls_on(ONE).count(), 0);
    assert!(!bench.has_room(ONE));
    bench.milliseconds(500);
    let line = bench.line_of(HELP);
    bench.ours(line, U0);
    bench.signal(rings(line));
    assert!(!bench.has_room(ONE));
    bench.gone(HELP, Gone::HungUp);
    assert!(bench.has_room(ONE));
    bench.ordinary(1003);
    assert!(!bench.has_room(ONE));
}

/// The provider needs a moment to see that the last call is over. Until then it refuses the next
/// one, although the line is free by our count.
#[test]
fn whoever_hangs_up_and_dials_again_finds_their_place() {
    let caller = || Caller::Device(device("101", 1));
    let next = urgent(2);
    // The phone has hung up, and dials again so much later.
    let dialled_again = |ordinary: u16, milliseconds: u64| {
        let mut bench = Bench::busy(1, ordinary + 1, ordinary.into());
        assert_eq!(bench.dials(1, &caller(), usize::MAX), (vec![], true));
        bench.gone(HELP, Gone::HungUp);
        bench.milliseconds(milliseconds);
        bench.call_from(next, caller(), "000");
        bench
    };
    let refuses = |bench: &mut Bench| {
        let line = bench.line_of(next);
        assert_eq!(called(&bench.ours(line, U0)), [1]);
        bench.refuses(line, 486)
    };
    for ordinary in [0, 1] {
        for refused in [1, 2] {
            let mut bench = dialled_again(ordinary, 999);
            for _ in 0..refused {
                assert_eq!(refuses(&mut bench).len(), 1);
                assert_eq!(bench.milliseconds(499), []);
                assert_eq!(bench.milliseconds(1).len(), 2);
            }
            let line = bench.line_of(next);
            assert_eq!(called(&bench.ours(line, U0)), [1]);
            let progress = SignalOrder::Progress {
                leg: next,
                early: None,
            };
            assert_eq!(bench.signal(rings(line)), [Output::Signal(progress)]);
            assert_eq!(bench.ordinary_calls(), usize::from(ordinary));
        }

        // It does not help, or was too long ago.
        for (milliseconds, more) in [(999, 2), (2000, 0)] {
            let mut bench = dialled_again(ordinary, milliseconds);
            for _ in 0..more {
                refuses(&mut bench);
                bench.milliseconds(500);
            }
            let out = refuses(&mut bench);
            assert_eq!(out.contains(&play(next)), ordinary == 0, "{milliseconds}");
            let ended = [(1001, Cause::MadeRoom)];
            assert_eq!(ends(&out), ended[..ordinary.into()], "{milliseconds}");
        }
    }
}

/// Only what we have ended can still be there. It does not matter whose call it was, or which round
/// it is.
#[test]
fn a_line_that_has_ended_a_call_itself_does_not_count_it() {
    let other = urgent(2);
    for ends_itself in [false, true] {
        let mut bench = Bench::busy(1, 2, 0);
        bench.call_from(HELP, Caller::Device(device("101", 1)), "000");
        let line = bench.line_of(HELP);
        bench.ours(line, U0);
        assert!(bench.refuses(line, 404).contains(&play(HELP)));
        bench.ours(HELP, T0);
        bench.ready(HELP);
        bench.call_from(other, Caller::Device(device("102", 1)), "000");
        let line = bench.line_of(other);
        bench.ours(line, U0);
        bench.signal(rings(line));
        bench.wait(9);
        if ends_itself {
            bench.gone(line, Gone::HungUp);
        }
        bench.gone(other, Gone::Cancelled);
        bench.wait(1);
        for n in 1..=3 {
            assert_eq!(bench.is_tried(HELP), n == 1 || !ends_itself, "{n}");
            if bench.is_tried(HELP) {
                let line = bench.line_of(HELP);
                assert_eq!(called(&bench.ours(line, U0)), [1]);
                bench.refuses(line, 486);
            }
            bench.milliseconds(500);
        }
        assert!(!bench.is_tried(HELP));
    }
}

/// It is about the number or about our message, so room would not help.
#[test]
fn a_reply_that_does_not_speak_of_room_ends_nobodys_call() {
    for code in [0, 302, 400, 401, 404, 407, 488, 604] {
        let mut bench = Bench::busy(2, 20, 10);
        bench.call_from(HELP, Caller::Device(device("101", 1)), "000");
        bench.ours(line(11), U0);
        let expected = [&[close(line(11))][..], &tries(line(12), HELP)].concat();
        assert_eq!(bench.refuses(line(11), code), expected, "{code}");
        bench.ours(line(12), U0);
        bench.takes(line(12));
        bench.ends_with_others(10);
    }
}

/// However many rounds there are.
#[test]
fn one_call_for_help_ends_one_call_on_a_line() {
    for most in [10, 20] {
        let mut bench = Bench::busy(1, most, 10);
        let mut out = bench.call_from(HELP, Caller::Device(device("101", 1)), "000");
        let mut ended = Vec::new();
        let mut calls = 0;
        for _ in 0..400 {
            ended.extend(ends(&out));
            if out.contains(&play(HELP)) {
                bench.ours(HELP, T0);
                bench.ready(HELP);
            }
            if bench.is_tried(HELP) {
                let line = bench.line_of(HELP);
                calls += called(&bench.ours(line, U0)).len();
                out = bench.refuses(line, 503);
            } else {
                out = bench.milliseconds(500);
            }
        }
        assert!(bench.exchange.help.is_empty());
        assert_eq!(ended, [(1010, Cause::MadeRoom)], "{most}");
        // Three in the first round, and one that was not expected to be refused.
        let first = limits::ROOM_TRIES + usize::from(most == 20);
        assert_eq!(calls, first + limits::MORE_ROUNDS, "{most}");
    }
}

/// Once a minute for all of them together, and only if the line is full by our count.
#[test]
fn those_who_have_not_signed_in_end_fewer_calls() {
    let mut bench = Bench::busy(1, 20, 10);
    assert_eq!(bench.dials(1, &STRANGER, 10), (vec![], false));

    let mut bench = Bench::busy(1, 10, 10);
    let dial = |bench: &mut Bench, n: u8| {
        let out = bench.help_from(n, STRANGER);
        let leg = urgent(n.into());
        let line = bench.line_of(leg);
        assert_eq!(called(&bench.ours(line, U0)), [1]);
        bench.signal(rings(line));
        ends(&out)
    };
    assert_eq!(dial(&mut bench, 1), [(1010, Cause::MadeRoom)]);
    // The line is full again, and is called all the same.
    assert_eq!(dial(&mut bench, 2), []);
    bench.wait(59);
    assert_eq!(dial(&mut bench, 3), []);
    bench.wait(1);
    assert_eq!(dial(&mut bench, 4), [(1009, Cause::MadeRoom)]);
    // A phone that has signed in does not wait for that.
    let from = Caller::Device(device("101", 1));
    let out = bench.call_from(urgent(5), from, "000");
    assert_eq!(ends(&out), [(1008, Cause::MadeRoom)]);
}

/// At most the one call that was to end is over, and the line can still be answered.
#[test]
fn whatever_breaks_while_room_is_made_the_others_go_on() {
    let mut told_no = 0;
    for fuse in 0.. {
        let mut bench = Bench::busy(1, 3, 3);
        bench.exchange.fuse = Some(fuse);
        bench.call_from(HELP, Caller::Device(device("101", 1)), "000");
        if bench.exchange.fuse.take().is_some() {
            assert!(told_no > 0 && fuse > told_no);
            break;
        }
        assert_eq!(bench.exchange.caught(), 1);
        let is_over = bench.exchange.help.is_empty();
        assert!(bench.ordinary_calls() >= 2, "{fuse}");
        assert!(!is_over || bench.ordinary_calls() == 3, "{fuse}");
        // If nobody can say how to make room, it is called without any.
        let count = bench.exchange.calls_on(ONE).count();
        assert!(count == 3 || (count == 4 && !is_over), "{fuse}");
        if is_over {
            told_no += 1;
        }
    }
}

/// What the line says is not heard any more, so the call would never end.
#[test]
fn an_ordinary_call_ends_with_its_line_and_one_for_help_does_not() {
    let mut bench = Bench::busy(2, 5, 3);
    // One more rings there, and one stays in the office.
    bench.call_from(theirs(2001), someone(40), "102");
    let rings = bench.exchange.legs[&theirs(2001)].call;
    let call = bench.exchange.calls.get_mut(&rings).unwrap();
    call.put_on_line(ONE);
    bench.call_from(theirs(2002), someone(44), "102");
    assert_eq!(bench.dials(1, &Caller::Device(device("101", 1)), 5).0, []);
    let line = bench.line_of(HELP);

    let mut site = Site::clone(&bench.exchange.site);
    let first = site.trunks.remove(0);
    let mut only_the_first = site.clone();
    only_the_first.trunks = vec![first];
    // The other line has nobody.
    assert_eq!(bench.handle(Input::Site(Arc::new(only_the_first))), []);
    let out = bench.handle(Input::Site(Arc::new(site)));
    let expected = [
        (1001, Cause::NoTrunk),
        (1002, Cause::NoTrunk),
        (1003, Cause::NoTrunk),
        // Nobody else can take this one.
        (2001, Cause::Offline),
    ];
    assert_eq!(ends(&out), expected);
    assert_eq!(bench.ordinary_calls(), 1);

    bench.takes(line);
    let mut without_lines = Site::clone(&bench.exchange.site);
    without_lines.trunks.clear();
    assert_eq!(bench.handle(Input::Site(Arc::new(without_lines))), []);
    bench.wait(3600);
    let expected = [end(HELP, Cause::HungUp), close(HELP), close(line)];
    assert_eq!(bench.gone(line, Gone::HungUp), expected);
}
