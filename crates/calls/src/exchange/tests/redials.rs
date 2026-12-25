//! Somebody dials 000 again and again at a site that has lines.

use super::{
    emergency::urgent,
    lines::{called, line, tries},
    places::{One, at_home, elsewhere, stranger},
    *,
};

impl Bench {
    /// Whether a line is tried at once.
    fn goes_out(&mut self, n: u64, one: &One) -> bool {
        self.dial_only(n, one);
        self.is_tried(urgent(n))
    }

    /// The lines that are tried now and have not heard of the call yet.
    fn new_lines(&self) -> Vec<LegId> {
        let legs = self.exchange.legs.iter();
        let new = legs.filter(|(_, known)| known.line.is_some() && !known.leg.in_signalling);
        new.map(|(leg, _)| *leg).collect()
    }

    /// Dials so many times, one call in a second, and hangs up each time when a line has it.
    #[track_caller]
    fn dials_and_hangs_up(&mut self, first: u64, count: u64, one: &One) {
        for n in first..first + count {
            assert!(self.goes_out(n, one), "{n}");
            let line = self.line_of(urgent(n));
            assert_eq!(called(&self.ours(line, U0)), [1]);
            self.now += Duration::from_secs(1);
            self.gone(urgent(n), Gone::Cancelled);
        }
    }
}

#[test]
fn the_seventh_call_waits_for_two_seconds_and_nobody_else_does() {
    for one in [at_home(1), elsewhere(1, 1), stranger(1)] {
        let mut bench = Bench::with_lines(1);
        bench.dials_and_hangs_up(1, 6, &one);
        assert!(!bench.goes_out(7, &one));
        let others = [at_home(1), elsewhere(1, 1), stranger(1), stranger(2)];
        for (n, other) in (20..).zip(&others) {
            assert_eq!(bench.goes_out(n, other), *other != one, "{one:?} {other:?}");
            bench.gone(urgent(n), Gone::Cancelled);
        }
    }

    let one = at_home(1);
    let mut bench = Bench::with_lines(1);
    bench.dials_and_hangs_up(1, 6, &one);
    assert!(!bench.goes_out(7, &one));
    assert_eq!(bench.milliseconds(1999), []);
    assert_eq!(bench.milliseconds(1), tries(line(7), urgent(7)));
    assert_eq!(called(&bench.ours(line(7), U0)), [1]);
    // Somebody answers, so the next one does not wait.
    bench.answer(line(7));
    bench.agreed(line(7));
    bench.ours(urgent(7), T0);
    bench.gone(urgent(7), Gone::HungUp);
    assert!(bench.is_empty());
    bench.dials_and_hangs_up(8, 6, &one);
    assert!(!bench.goes_out(14, &one));
    // A minute later, it is as if nothing had been.
    bench.gone(urgent(14), Gone::Cancelled);
    bench.wait(60);
    assert!(bench.goes_out(15, &one));
}

/// The phone may not have hung up, and then its last call ends all the same.
#[test]
fn whoever_dials_again_waits_for_what_is_left() {
    for hangs_up in [true, false] {
        let one = at_home(1);
        let mut bench = Bench::with_lines(1);
        bench.dials_and_hangs_up(1, 6, &one);
        for n in 7..=10 {
            assert!(!bench.goes_out(n, &one));
            assert_eq!(bench.exchange.help.len(), 1);
            if hangs_up && n < 10 {
                bench.gone(urgent(n), Gone::Cancelled);
            }
            bench.milliseconds(499);
        }
        assert_eq!(bench.milliseconds(4), tries(line(7), urgent(10)));
        assert_eq!(bench.exchange.help.len(), 1);
    }
}

/// None of these is anything that the caller has done.
#[test]
fn a_call_that_no_line_could_take_makes_nobody_wait() {
    type Act = fn(&mut Bench, u64, LegId);
    let acts: [Act; 4] = [
        |bench, n, line| {
            bench.refuses(line, 486);
            bench.gone(urgent(n), Gone::HungUp);
        },
        // It has heard the sentence, and then the line has begun to ring.
        |bench, n, line| {
            bench.wait(4);
            bench.signal(rings(line));
            bench.gone(urgent(n), Gone::HungUp);
        },
        |bench, n, _| {
            bench.gone(urgent(n), Gone::Lost);
        },
        // Somebody has answered.
        |bench, n, line| {
            bench.answer(line);
            bench.gone(urgent(n), Gone::HungUp);
        },
    ];
    for act in acts {
        let one = stranger(1);
        let mut bench = Bench::with_lines(1);
        for n in 1..=12 {
            assert!(bench.goes_out(n, &one), "{n}");
            let line = bench.line_of(urgent(n));
            bench.ours(line, U0);
            act(&mut bench, n, line);
            assert!(bench.is_empty());
        }
    }
}

/// A provider can shut out the whole line for that.
#[test]
fn a_phone_that_dials_all_the_time_reaches_each_line_every_two_seconds() {
    let mut bench = Bench::with_lines(2);
    let mut calls = BTreeMap::from([(1, 0), (2, 0)]);
    for n in 1..=1200 {
        bench.dial_only(n, &at_home(1));
        // Both lines refuse at once.
        while let [line, ..] = bench.new_lines()[..] {
            for trunk in called(&bench.ours(line, U0)) {
                *calls.get_mut(&trunk).unwrap() += 1;
            }
            bench.refuses(line, 404);
        }
        if n % 100 == 0 {
            let other = 5000 + n;
            assert!(bench.goes_out(other, &elsewhere(2, 1)), "{n}");
            bench.gone(urgent(other), Gone::Cancelled);
        }
        bench.milliseconds(50);
    }
    let is_right = |count: &i32| (45..=50).contains(count);
    assert!(calls.values().all(is_right), "{calls:?}");
}

/// They count together, but nobody knows whether they are the same.
#[test]
fn whoever_waits_loses_nothing_to_somebody_at_another_address() {
    let away = [elsewhere(1, 1), elsewhere(1, 2)];
    let mut with_a_phone = Bench::with_lines(1);
    with_a_phone.dials_and_hangs_up(1, 6, &away[0]);

    // Nobody else has a place among those who are counted one by one.
    let mut with_strangers = Bench::with_lines(1);
    for n in 0..limits::STRANGERS_COUNTED {
        let [high, low] = u16::try_from(n).unwrap().to_be_bytes();
        let one = One {
            address: [10, 0, high, low],
            ..stranger(1)
        };
        let n = 1000 + n as u64;
        with_strangers.dial_only(n, &one);
        with_strangers.gone(urgent(n), Gone::Cancelled);
    }
    for n in 1..=20 {
        with_strangers.dials_and_hangs_up(n.into(), 1, &stranger(n));
    }
    let strangers = [stranger(101), stranger(102)];

    for (mut bench, [one, other]) in [(with_a_phone, away), (with_strangers, strangers)] {
        assert!(!bench.goes_out(51, &one));
        bench.milliseconds(1500);
        assert!(!bench.goes_out(52, &other));
        assert_eq!(bench.exchange.help.len(), 2);
        bench.milliseconds(499);
        assert_eq!(bench.new_lines(), []);
        bench.milliseconds(1);
        assert_eq!(bench.new_lines().len(), 2);
    }
}

#[test]
fn if_the_count_breaks_nobody_waits() {
    let one = at_home(1);
    let mut went_out = 0;
    for fuse in 0.. {
        let mut bench = Bench::with_lines(1);
        bench.dials_and_hangs_up(1, 6, &one);
        bench.exchange.fuse = Some(fuse);
        let is_out = bench.goes_out(7, &one);
        if bench.exchange.fuse.take().is_some() {
            break;
        }
        assert_eq!(bench.exchange.caught(), 1);
        if is_out {
            went_out += 1;
            bench.gone(urgent(7), Gone::Cancelled);
            assert!(bench.goes_out(8, &one));
            continue;
        }
        // Whatever else has broken: the phone is told no, or hears the sentence, or a line is tried.
        bench.wait(2);
        let mut help = bench.exchange.help.values();
        assert!(help.all(|help| help.hears_sentence() || help.parties().count() > 1));
    }
    // Before it was asked, and after that.
    assert_eq!(went_out, 2);
}
