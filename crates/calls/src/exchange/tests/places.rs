//! How many calls for help there can be at once, and which of them gives way to which.

use super::{emergency::urgent, lines::site_with_lines, *};

/// A little more than this, and somebody has heard the sentence whole.
const NOT_WHOLE: Duration = Duration::from_millis(10_400);
const REST: Duration = Duration::from_millis(100);
const WHOLE: Duration = limits::SENTENCE_HEARD_AFTER;
const MOST: u64 = limits::EMERGENCY_CALLS as u64;

/// A phone, and where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct One {
    pub from: Caller,
    pub address: [u8; 4],
    pub is_at_home: bool,
}

/// One that has signed in, of which there are enough.
pub fn at_home(n: u8) -> One {
    One {
        from: Caller::Device(device("101", n)),
        address: [192, 168, 1, n],
        is_at_home: true,
    }
}

/// The phone `n` or somebody who has its password, somewhere else.
pub fn elsewhere(n: u8, address: u8) -> One {
    One {
        address: [203, 0, 113, address],
        is_at_home: false,
        ..at_home(n)
    }
}

pub fn stranger(n: u8) -> One {
    One {
        from: STRANGER,
        address: [192, 168, 9, n],
        is_at_home: false,
    }
}

/// Somebody who gives the name of phone `n`.
fn by_name(n: u8, address: u8) -> One {
    One {
        from: over_tls("101", n),
        ..elsewhere(n, address)
    }
}

/// Which calls are over, and why.
type Ends = Vec<(u64, Cause)>;

fn ends(out: &[Output]) -> Ends {
    let ends = out.iter().filter_map(|output| match output {
        Output::Signal(SignalOrder::End { leg, why }) => Some((leg.n, *why)),
        _ => None,
    });
    ends.collect()
}

impl Bench {
    /// Dials 000 without waiting for the sentence.
    pub fn dial_only(&mut self, n: u64, one: &One) -> Ends {
        self.dial_with(n, one, Some(sdp("offer of the caller")))
    }

    fn dial_with(&mut self, n: u64, one: &One, offer: Option<Sdp>) -> Ends {
        let leg = urgent(n);
        let out = self.signal(SignalEvent::Called {
            leg,
            record: record_of(leg),
            from: one.from.clone(),
            address: whence(&one.from, one.address),
            is_at_home: one.is_at_home,
            dialled: Dialled::parse("000").unwrap(),
            unknown: None,
            shown: None,
            sdp: offer,
        });
        ends(&out)
    }

    /// Dials 000, and the sentence begins at once if this phone can hear it.
    fn dial(&mut self, n: u64, one: &One) -> Ends {
        let ends = self.dial_only(n, one);
        self.ours(urgent(n), T0);
        self.ready(urgent(n));
        let is_refused = ends.iter().any(|(ended, _)| *ended == n);
        assert_eq!(self.hears(n), !is_refused, "{ends:?}");
        ends
    }

    fn listener(&self, n: u64) -> Option<&Listener> {
        let known = self.exchange.legs.get(&urgent(n))?;
        Some(&self.exchange.help[&known.call].listener)
    }

    fn hears(&self, n: u64) -> bool {
        self.listener(n).is_some()
    }

    fn is_protected(&self, n: u64) -> bool {
        self.listener(n).unwrap().is_protected
    }

    fn pass(&mut self, time: Duration) -> Ends {
        self.now += time;
        ends(&self.wait(0))
    }

    /// The engine has neither a list from the server nor one on the disk.
    fn without_a_list() -> Self {
        let mut bench = Self::empty();
        let site = Site::empty(DatabaseId::generate(&mut Repeatable::new(1)));
        assert_eq!(site.revision, 0);
        assert_eq!(bench.handle(Input::Site(Arc::new(site))), []);
        bench
    }
}

/// Whoever dials again has given up the call before.
#[test]
fn everybody_has_so_many_calls_and_a_new_one_takes_the_place_of_the_oldest() {
    for (one, most) in [
        (at_home(1), 2),
        (elsewhere(1, 1), 2),
        (stranger(1), 1),
        (at_home(9), 2),
    ] {
        let mut bench = Bench::new();
        for n in 1..=most {
            assert_eq!(bench.dial(n, &one), []);
        }
        for n in most + 1..100 {
            assert_eq!(bench.dial(n, &one), [(n - most, Cause::MadeRoom)]);
            assert_eq!(bench.exchange.help.len() as u64, most);
        }
        // As soon as one is over, there is a place.
        bench.gone(urgent(99), Gone::HungUp);
        assert_eq!(bench.dial(100, &one), []);
    }
}

#[test]
fn four_strangers_of_each_way_can_call_at_once() {
    let mut bench = Bench::new();
    for n in 1..=4 {
        assert_eq!(bench.dial(n.into(), &stranger(n)), []);
        assert_eq!(bench.dial(100 + u64::from(n), &by_name(n, n)), []);
    }
    let out = bench.dial_only(5, &stranger(5));
    assert_eq!(out, [(5, Cause::Full)]);
    assert_eq!(bench.dial_only(105, &by_name(5, 5)), [(105, Cause::Full)]);
    // Whoever has signed in is not concerned.
    for n in 1..=6 {
        for call in [200, 300] {
            assert_eq!(bench.dial(call + u64::from(n), &at_home(n)), []);
        }
    }
    assert_eq!(bench.exchange.help.len() as u64, MOST);
}

/// Everybody who is refused is written down as well.
#[test]
fn whoever_has_no_place_has_an_entry() {
    let mut bench = Bench::new();
    for n in 1..=4 {
        bench.dial(n.into(), &stranger(n));
    }
    let leg = urgent(5);
    let out = bench.signal(SignalEvent::Called {
        leg,
        record: record_of(leg),
        from: STRANGER,
        address: Where::Direct([192, 168, 9, 5].into()),
        is_at_home: false,
        dialled: Dialled::parse("000").unwrap(),
        unknown: None,
        shown: None,
        sdp: None,
    });
    assert_eq!(out[0], end(leg, Cause::Full));
    let [Output::Journal(Store::Emergency, Entry::Emergency { record, .. })] = &out[1..] else {
        panic!("{out:?}");
    };
    assert_eq!(*record, record_of(leg));
}

/// Then all phones of an office call without a sign-in.
#[test]
fn while_nobody_can_sign_in_twenty_strangers_can_call_at_once() {
    let mut bench = Bench::without_a_list();
    for n in 1..=20 {
        assert_eq!(bench.dial(n.into(), &stranger(n)), []);
    }
    // For the first one it begins anew, as after a round in which it could not hear it.
    bench.pass(REST);
    bench.ready(urgent(1));
    bench.pass(NOT_WHOLE - REST);
    assert_eq!(bench.dial_only(21, &stranger(21)), [(21, Cause::Full)]);
    bench.pass(REST);
    assert_eq!(bench.dial(22, &stranger(21)), [(2, Cause::MadeRoom)]);
    assert_eq!(bench.dial(23, &stranger(23)), [(3, Cause::MadeRoom)]);

    // A list without any phone is a list.
    let mut site = Site::empty(DatabaseId::generate(&mut Repeatable::new(1)));
    site.revision = 1;
    let mut bench = Bench::empty();
    bench.handle(Input::Site(Arc::new(site)));
    for n in 1..=4 {
        assert_eq!(bench.dial(n.into(), &stranger(n)), []);
    }
    assert_eq!(bench.dial_only(5, &stranger(5)), [(5, Cause::Full)]);
}

#[test]
fn twenty_calls_can_be_there_in_all() {
    let mut bench = Bench::new();
    for n in 1..=3 {
        assert_eq!(bench.dial(n.into(), &stranger(n)), []);
    }
    for n in 1..=2 {
        assert_eq!(bench.dial(10 + u64::from(n), &by_name(n, n)), []);
    }
    for n in 1..=15 {
        assert_eq!(bench.dial(20 + u64::from(n), &at_home(n)), []);
        // They have not heard it whole when the next ones come.
        assert_eq!(bench.pass(REST), []);
    }
    // Those that have come over TLS give way first and in any case, and never get such a place.
    assert_eq!(bench.dial_only(50, &by_name(3, 3)), [(50, Cause::Full)]);
    assert_eq!(bench.dial(51, &stranger(4)), [(11, Cause::MadeRoom)]);
    assert_eq!(bench.dial(52, &at_home(16)), [(12, Cause::MadeRoom)]);
    for (n, one) in [(53, at_home(17)), (54, elsewhere(1, 1)), (55, at_home(1))] {
        assert_eq!(bench.dial_only(n, &one), [(n, Cause::Full)]);
    }
    // Whoever has heard it whole gives way to everybody but those, the first one first.
    bench.pass(WHOLE);
    assert_eq!(bench.dial_only(56, &by_name(3, 3)), [(56, Cause::Full)]);
    assert_eq!(bench.dial(57, &at_home(17)), [(1, Cause::MadeRoom)]);
    assert_eq!(bench.dial(58, &elsewhere(1, 1)), [(2, Cause::MadeRoom)]);
    assert_eq!(bench.exchange.help.len() as u64, MOST);
}

/// Somebody else has the password of this phone.
#[test]
fn two_addresses_with_one_password_end_no_call_of_each_other() {
    let (here, there) = (at_home(1), elsewhere(1, 1));
    let mut bench = Bench::new();
    for (n, one) in [(1, &here), (2, &there), (3, &here), (4, &there)] {
        assert_eq!(bench.dial(n, one), []);
    }
    for n in (5..101).step_by(2) {
        assert_eq!(bench.dial(n, &there).len(), 1);
        assert!(bench.hears(1) && bench.hears(3));
    }
    assert_eq!(bench.dial(101, &here), [(1, Cause::MadeRoom)]);
    assert!(bench.hears(99) && bench.hears(97) && bench.hears(3));
    // Nor does somebody who only gives its name.
    assert_eq!(bench.dial(102, &by_name(1, 1)), []);
    assert_eq!(bench.exchange.help.len(), 5);
}

/// A phone that is moved from place to place, or a password that several have.
#[test]
fn away_from_home_everybody_has_one_call_before_anybody_has_two() {
    let [a, b, c] = [1, 2, 3].map(|address| elsewhere(1, address));
    let mut bench = Bench::new();
    assert_eq!(bench.dial(1, &a), []);
    assert_eq!(bench.dial(2, &a), []);
    assert_eq!(bench.dial(3, &b), [(1, Cause::MadeRoom)]);
    // Nobody has two, so nobody gives way. The new one hears that there is no line all the same.
    assert_eq!(bench.dial(4, &c), []);
    let has_place = |bench: &Bench, n| bench.listener(n).unwrap().has_place;
    assert_eq!([2, 3, 4].map(|n| has_place(&bench, n)), [true, true, false]);
    // Whoever dials again ends their own call.
    assert_eq!(bench.dial(5, &b), [(3, Cause::MadeRoom)]);
    assert_eq!(bench.dial(6, &a), [(2, Cause::MadeRoom)]);
    // And there is a place again when one is over.
    bench.gone(urgent(6), Gone::HungUp);
    assert_eq!(bench.dial(7, &c), [(4, Cause::MadeRoom)]);
    assert!(has_place(&bench, 7));
}

/// It has no place that somebody could need, only a leg. Whoever dials again has given it up.
#[test]
fn an_own_call_without_a_place_ends_when_its_address_dials_again() {
    let [a, b, c] = [1, 2, 3].map(|address| elsewhere(1, address));
    let mut bench = Bench::new();
    for (n, one) in [(1, &a), (2, &b), (3, &c)] {
        assert_eq!(bench.dial(n, one), []);
    }
    for n in 4..100 {
        assert_eq!(bench.dial(n, &c), [(n - 1, Cause::MadeRoom)]);
        assert!(!bench.listener(n).unwrap().has_place);
        assert_eq!(bench.exchange.legs.len(), 3);
    }

    // Anybody at the same address can give the same name, so there it has to be silent.
    let (one, other) = (by_name(1, 1), by_name(1, 2));
    let mut bench = Bench::new();
    for (n, one) in [(1, &one), (2, &other), (3, &other)] {
        assert_eq!(bench.dial(n, one), []);
    }
    let (leg, since) = (urgent(2), bench.now);
    bench.sound(SoundEvent::Quiet { leg, since });
    assert_eq!(bench.dial(4, &other), [(2, Cause::MadeRoom)]);
    assert!(bench.hears(1) && bench.hears(3));
}

/// Anybody on the internet can give a name. So whoever gave it first loses the call only if nothing
/// comes from there any more.
#[test]
fn over_tls_only_a_silent_call_of_the_same_name_gives_way() {
    let (one, other) = (by_name(1, 1), by_name(1, 2));
    let mut bench = Bench::new();
    let quiet = |bench: &mut Bench, n, is_quiet: bool| {
        let (leg, since) = (urgent(n), bench.now);
        let event = match is_quiet {
            true => SoundEvent::Quiet { leg, since },
            false => SoundEvent::FirstSound { leg },
        };
        assert_eq!(bench.sound(event), []);
    };
    assert_eq!(bench.dial(1, &one), []);
    assert_eq!(bench.dial(2, &other), []);
    assert!(!bench.listener(2).unwrap().has_place);
    bench.gone(urgent(2), Gone::HungUp);
    quiet(&mut bench, 1, true);
    quiet(&mut bench, 1, false);
    assert_eq!(bench.dial(3, &one), []);
    bench.gone(urgent(3), Gone::HungUp);
    quiet(&mut bench, 1, true);
    assert_eq!(bench.dial(4, &other), [(1, Cause::MadeRoom)]);

    // However long the others have heard it, another name gets none of their places.
    for n in 2..=4 {
        assert_eq!(bench.dial(10 + u64::from(n), &by_name(n, n)), []);
        quiet(&mut bench, 10 + u64::from(n), true);
    }
    bench.pass(WHOLE);
    assert_eq!(bench.dial_only(20, &by_name(5, 5)), [(20, Cause::Full)]);
}

/// Sound says again and again that nothing comes from a phone, and does not say when only something
/// else than sound comes again. A muted phone would lose its call by that.
#[test]
fn a_call_is_silent_only_until_sound_would_say_so_again() {
    let (one, other) = (by_name(1, 1), by_name(1, 2));
    let again = limits::EMERGENCY_QUIET_BEFORE_ASKING;
    let after = |times: u32, time: Duration| {
        let mut bench = Bench::new();
        assert_eq!(bench.dial(1, &one), []);
        let (leg, since) = (urgent(1), bench.now);
        for _ in 0..times {
            assert_eq!(bench.pass(again), []);
            assert_eq!(bench.sound(SoundEvent::Quiet { leg, since }), []);
        }
        assert_eq!(bench.pass(time), []);
        let ends = bench.dial(2, &other);
        assert_eq!(bench.listener(2).unwrap().has_place, !ends.is_empty());
        ends
    };
    let just_before = again - Duration::from_millis(1);
    for times in [1, 2] {
        assert_eq!(after(times, just_before), [(1, Cause::MadeRoom)]);
        assert_eq!(after(times, again), []);
    }
}

/// The table in which strangers are counted has no room for this one.
#[test]
fn a_stranger_that_is_not_counted_has_one_call_and_is_protected() {
    let mut bench = Bench::new();
    for n in 0..limits::STRANGERS_COUNTED {
        let [high, low] = u16::try_from(n).unwrap().to_be_bytes();
        let leg = urgent(1000 + n as u64);
        bench.signal(SignalEvent::Called {
            leg,
            record: record_of(leg),
            from: STRANGER,
            address: Where::Direct([10, 0, high, low].into()),
            is_at_home: false,
            // From a text phone, which hears nothing.
            dialled: Dialled::parse("106").unwrap(),
            unknown: None,
            shown: None,
            sdp: None,
        });
    }
    assert!(bench.exchange.help.is_empty());
    assert_eq!(bench.dial(1, &stranger(1)), []);
    for n in 2..=5 {
        assert_eq!(bench.dial(n, &stranger(1)), [(n - 1, Cause::MadeRoom)]);
        assert_eq!(bench.exchange.help.len(), 1);
        assert!(bench.is_protected(n));
        bench.pass(Duration::from_secs(10));
    }
}

/// Each second everybody dials who hears nothing.
#[test]
fn in_a_flood_everybody_who_has_time_hears_it_whole() {
    let mut bench = Bench::new();
    let mut n = 0;
    // For each of them: the call, when it began, and how long they had listened before.
    let mut calls = [None; 30];
    let mut listened = [Duration::ZERO; 30];
    let mut whole = 0;
    for _ in 0..115 {
        for who in 0..30 {
            if calls[who].is_some() {
                continue;
            }
            n += 1;
            let ended = bench.dial(n, &stranger(who as u8));
            if bench.hears(n) {
                calls[who] = Some((n, bench.now, listened[who]));
            }
            for (over, why) in ended.into_iter().filter(|(over, _)| *over != n) {
                assert_eq!(why, Cause::MadeRoom);
                let is_this = |it: &Option<(u64, Duration, Duration)>| {
                    it.is_some_and(|(call, ..)| call == over)
                };
                let other = calls.iter().position(is_this).unwrap();
                let (_, began, before) = calls[other].take().unwrap();
                let time = bench.now - began;
                assert!(time >= WHOLE || before >= limits::SENTENCE_PROTECTED);
                listened[other] += time;
                whole += u32::from(time >= WHOLE);
            }
        }
        assert_eq!(bench.exchange.help.len(), 4);
        assert_eq!(bench.pass(Duration::from_secs(1)), []);
    }
    // In each of the four places one after the other.
    assert!(whole >= 30, "{whole}");
}

/// Some keep all places by dialling again before they have heard it whole, and one more dials every
/// second.
#[test]
fn whoever_dials_again_and_again_keeps_nobody_out_for_long() {
    let strangers = |count: u8| (1..=count).map(stranger).collect::<Vec<_>>();
    // Each of them has two calls.
    let phones: Vec<_> = (1..=10).chain(1..=10).map(at_home).collect();
    for (mut bench, crowd, one) in [
        (Bench::new(), strangers(4), stranger(99)),
        (Bench::without_a_list(), strangers(20), stranger(99)),
        (Bench::new(), phones.clone(), at_home(99)),
        (Bench::new(), phones.clone(), elsewhere(1, 1)),
        (Bench::new(), phones, stranger(99)),
    ] {
        let mut n = 1000;
        let mut got_it = None;
        for second in 0..60 {
            if second % 10 == 0 {
                for one in &crowd {
                    n += 1;
                    bench.dial(n, one);
                }
            }
            if got_it.is_none() && bench.dial(second + 1, &one)[..] != [(second + 1, Cause::Full)] {
                got_it = Some(second);
            }
            // Then nobody takes it away before the end.
            if let Some(since) = got_it.filter(|since| second <= since + 10) {
                assert!(bench.hears(since + 1), "{second}");
            }
            bench.pass(Duration::from_secs(1));
        }
        assert!(got_it.is_some_and(|second| second <= 32), "{got_it:?}");
    }
}

/// Somebody in a panic hangs up and dials again. All places are wanted.
#[test]
fn a_few_short_calls_cost_nobody_their_place() {
    let caller = stranger(1);
    for short in [2, 3] {
        let mut bench = Bench::new();
        for n in 2..=4 {
            bench.dial(n.into(), &stranger(n));
        }
        let mut others = 1000;
        for call in 0..=short {
            bench.dial(100 + call, &caller);
            let seconds = if call == short { 10 } else { 2 };
            for _ in 0..seconds {
                bench.pass(Duration::from_secs(1));
                others += 1;
                bench.dial(others, &stranger(200));
                assert!(bench.hears(100 + call));
            }
        }
        bench.pass(WHOLE - Duration::from_secs(10));
        assert!(bench.hears(100 + short));
    }
}

/// Uses up the time of whoever this is.
fn use_up(bench: &mut Bench, first: u64, one: &One) {
    assert_eq!(bench.dial(first, one), []);
    assert!(bench.is_protected(first));
    bench.pass(Duration::from_secs(11));
    bench.gone(urgent(first), Gone::HungUp);
    assert_eq!(bench.dial(first + 1, one), []);
    // It has begun in time, so it is heard to its end.
    assert!(bench.is_protected(first + 1));
    bench.pass(Duration::from_secs(10));
    bench.gone(urgent(first + 1), Gone::HungUp);
    assert_eq!(bench.dial(first + 2, one), []);
    assert!(!bench.is_protected(first + 2));
    bench.gone(urgent(first + 2), Gone::HungUp);
}

#[test]
fn nobody_uses_up_the_time_of_somebody_else() {
    let all = [
        at_home(1),
        elsewhere(1, 1),
        by_name(1, 1),
        stranger(1),
        stranger(2),
        at_home(2),
        by_name(2, 1),
    ];
    for (place, one) in all.iter().enumerate() {
        let mut bench = Bench::new();
        use_up(&mut bench, 1, one);
        for (n, other) in (10..).zip(&all) {
            bench.dial(n, other);
            assert_eq!(
                bench.is_protected(n),
                n != 10 + place as u64,
                "{one:?} {other:?}"
            );
            bench.gone(urgent(n), Gone::HungUp);
        }
    }
    // A password counts for all other addresses together.
    let mut bench = Bench::new();
    use_up(&mut bench, 1, &elsewhere(1, 1));
    bench.dial(10, &elsewhere(1, 2));
    assert!(!bench.is_protected(10));
}

/// Without time left, nobody ends for somebody who is like that as well, and nobody at all as long
/// as nobody else dials.
#[test]
fn somebody_without_time_loses_the_place_only_to_somebody_with_time() {
    let mut bench = Bench::new();
    for n in 1..=5 {
        use_up(&mut bench, u64::from(n) * 10, &stranger(n));
    }
    for n in 1..=4 {
        assert_eq!(bench.dial(n.into(), &stranger(n)), []);
        bench.pass(REST);
    }
    assert_eq!(bench.dial_only(5, &stranger(5)), [(5, Cause::Full)]);
    // The one that hears it longest goes at once.
    assert_eq!(bench.dial(6, &stranger(6)), [(1, Cause::MadeRoom)]);
    assert_eq!(bench.dial(7, &stranger(7)), [(2, Cause::MadeRoom)]);

    let mut bench = Bench::new();
    for n in 1..=4 {
        use_up(&mut bench, u64::from(n) * 10, &stranger(n));
    }
    for n in 1..=4 {
        assert_eq!(bench.dial(n.into(), &stranger(n)), []);
    }
    assert_eq!(bench.pass(limits::SENTENCE_TIME - REST), []);
    // A place of somebody who has heard it whole is for everybody.
    assert_eq!(bench.dial(5, &stranger(1)), [(1, Cause::MadeRoom)]);
    use_up(&mut bench, 1000, &at_home(1));
    assert_eq!(bench.exchange.help.len(), 1);
}

/// The 10 minutes begin with a call, and not when the last ones are over, and no call within them
/// makes them longer.
#[test]
fn after_ten_minutes_the_time_is_there_again() {
    let one = stranger(1);
    let mut bench = Bench::new();
    let begin = bench.now;
    let at = |bench: &mut Bench, second: u64| {
        let time = begin + Duration::from_secs(second) - bench.now;
        bench.pass(time);
    };
    let is_protected = |bench: &mut Bench, n| {
        bench.dial(n, &one);
        let is_protected = bench.is_protected(n);
        bench.gone(urgent(n), Gone::HungUp);
        is_protected
    };
    use_up(&mut bench, 1, &one);
    at(&mut bench, 300);
    assert!(!is_protected(&mut bench, 10));
    at(&mut bench, 599);
    assert!(!is_protected(&mut bench, 11));
    // And somebody else gets the place at once.
    bench.dial(12, &one);
    for n in 2..=4 {
        bench.dial(20 + u64::from(n), &stranger(n));
    }
    assert_eq!(bench.dial(30, &stranger(5)), [(12, Cause::MadeRoom)]);
    for n in [22, 23, 24, 30] {
        bench.gone(urgent(n), Gone::HungUp);
    }

    at(&mut bench, 700);
    use_up(&mut bench, 40, &one);
    at(&mut bench, 1299);
    assert!(!is_protected(&mut bench, 50));
    at(&mut bench, 1300);
    assert!(is_protected(&mut bench, 51));
}

#[test]
fn two_calls_at_once_use_up_the_time_twice_as_fast() {
    let one = at_home(1);
    for (count, seconds, is_left) in [(1, 20, true), (1, 21, false), (2, 10, true), (2, 11, false)]
    {
        let mut bench = Bench::new();
        for n in 1..=count {
            bench.dial(n, &one);
        }
        bench.pass(Duration::from_secs(seconds));
        // They count while they go on, and afterwards.
        for n in 1..=count {
            bench.gone(urgent(n), Gone::HungUp);
        }
        bench.pass(Duration::from_secs(60));
        bench.dial(10, &one);
        assert_eq!(bench.is_protected(10), is_left, "{count} for {seconds} s");

        let mut bench = Bench::new();
        for n in 1..=count {
            bench.dial(n, &one);
        }
        bench.pass(Duration::from_secs(seconds));
        bench.dial(10, &one);
        assert_eq!(bench.is_protected(10), is_left, "{count} for {seconds} s");
    }
}

/// Whoever hangs up before the first word has used some of it as well.
#[test]
fn the_time_runs_from_the_order_and_not_from_the_first_word() {
    let one = stranger(1);
    let mut bench = Bench::new();
    let step = Duration::from_millis(199);
    let mut used = Duration::ZERO;
    let mut n = 0;
    while used < limits::SENTENCE_PROTECTED {
        n += 1;
        assert_eq!(bench.dial_only(n, &one), []);
        assert!(bench.is_protected(n));
        bench.pass(step);
        used += step;
        bench.gone(urgent(n), Gone::Cancelled);
    }
    bench.dial_only(n + 1, &one);
    assert!(!bench.is_protected(n + 1));
}

/// A phone can make sound wait, and begin anew after that. It has not heard the sentence whole then,
/// but it cannot keep a place for ever with it.
#[test]
fn a_sentence_that_begins_anew_is_protected_only_as_long_as_there_is_time() {
    let mut bench = Bench::new();
    for n in 1..=4 {
        bench.dial(n.into(), &stranger(n));
    }
    let every = Duration::from_secs(9);
    for n in 1..=2 {
        bench.pass(every);
        for call in 1..=4 {
            bench.ready(urgent(call));
        }
        assert_eq!(
            bench.dial_only(10 + n, &stranger(5)),
            [(10 + n, Cause::Full)]
        );
    }
    bench.pass(every);
    assert_eq!(bench.dial_only(20, &stranger(5)), [(20, Cause::Full)]);
    bench.ready(urgent(3));
    assert_eq!(bench.dial(21, &stranger(5)), [(3, Cause::MadeRoom)]);
}

/// Such a phone gets our offer and says with its reply where it listens. Until then nobody can know
/// whether anybody is there.
#[test]
fn a_call_that_waits_for_a_reply_keeps_its_place_as_long_as_there_is_time() {
    let begun = || {
        let mut bench = Bench::new();
        for n in 1..=4 {
            assert_eq!(bench.dial_with(n.into(), &stranger(n), None), []);
            bench.ours(urgent(n.into()), T0);
        }
        bench
    };
    let second = Duration::from_secs(1);
    let mut bench = begun();
    for n in 100..121 {
        assert_eq!(bench.dial_only(n, &stranger(5)), [(n, Cause::Full)]);
        assert_eq!(bench.pass(second), []);
    }
    assert_eq!(bench.dial(200, &stranger(5)), [(1, Cause::MadeRoom)]);

    // With a reply in time, it is heard whole. With a later one, it goes on as long as nobody else
    // needs the place.
    for (after, expected) in [(20, (300, Cause::Full)), (22, (1, Cause::MadeRoom))] {
        let mut bench = begun();
        bench.pass(second * after);
        for n in 1..=4 {
            let (leg, id, sdp) = (urgent(n), T0, sdp("their answer"));
            bench.signal(SignalEvent::Accepted { leg, id, sdp });
            bench.ready(leg);
        }
        bench.pass(NOT_WHOLE);
        assert_eq!(bench.dial_only(300, &stranger(5)), [expected]);
    }
}

const SECOND: Duration = Duration::from_secs(1);

impl Bench {
    /// The calls on lines that begin now.
    fn begin(&mut self) -> Vec<LegId> {
        let legs = self.exchange.legs.values().map(|known| &known.leg);
        let new = legs.filter(|leg| leg.id.maker == Maker::Exchange && !leg.in_signalling);
        let new: Vec<_> = new.map(|leg| leg.id).collect();
        for leg in &new {
            self.ours(*leg, U0);
        }
        new
    }

    /// The same, and all of them are refused at once.
    fn begin_in_vain(&mut self) {
        for leg in self.begin() {
            self.refuses(leg, 404);
        }
    }

    /// Dials 000 at a site whose line refuses, and hears the sentence.
    fn waits_for_a_line(&mut self, n: u64, one: &One) {
        assert_eq!(self.dial_only(n, one), []);
        self.begin_in_vain();
        self.ours(urgent(n), T0);
        self.ready(urgent(n));
        assert_eq!(self.listener(n).unwrap().stage, Stage::Listens);
    }

    /// As many strangers as there can be do that, and this many seconds pass. In each round the
    /// line refuses again, but the last second is not over yet.
    fn four_wait(&mut self, seconds: u64) {
        for n in 1..=4 {
            self.waits_for_a_line(n.into(), &stranger(n));
        }
        for second in 1..=seconds {
            assert_eq!(self.pass(SECOND), []);
            if second < seconds {
                self.begin_in_vain();
            }
        }
    }
}

/// Its line is tried again later, which can still help. But whoever has used up their time does not
/// keep others out for that.
#[test]
fn whoever_waits_for_a_round_keeps_the_place_as_long_as_there_is_time() {
    let new = stranger(6);
    let mut bench = Bench::with_lines(1);
    bench.four_wait(0);
    let protected = limits::SENTENCE_PROTECTED.as_secs();
    for n in 0..protected {
        assert_eq!(bench.dial_only(100 + n, &new), [(100 + n, Cause::Full)]);
        assert_eq!(bench.pass(SECOND), []);
        bench.begin_in_vain();
    }
    assert_eq!(bench.dial_only(200, &new), [(1, Cause::MadeRoom)]);

    // The first of them has used up half of it in a call before.
    let mut bench = Bench::new();
    assert_eq!(bench.dial(50, &stranger(1)), []);
    bench.pass(Duration::from_secs(11));
    bench.gone(urgent(50), Gone::HungUp);
    // And this one all of it.
    let without_time = stranger(5);
    use_up(&mut bench, 60, &without_time);
    bench.handle(Input::Site(Arc::new(site_with_lines(1))));
    bench.four_wait(0);
    assert_eq!(bench.pass(NOT_WHOLE), []);
    bench.begin_in_vain();
    assert_eq!(bench.dial_only(100, &new), [(100, Cause::Full)]);
    bench.pass(REST);
    // Somebody without time gets no place as long as there is a round left.
    let out = bench.dial_only(101, &without_time);
    assert_eq!(out, [(101, Cause::Full)]);
    assert_eq!(bench.dial_only(102, &new), [(1, Cause::MadeRoom)]);

    let mut bench = Bench::new();
    use_up(&mut bench, 60, &without_time);
    bench.handle(Input::Site(Arc::new(site_with_lines(1))));
    bench.four_wait(60);
    let out = bench.dial_only(100, &without_time);
    assert_eq!(out, [(100, Cause::Full)]);
    // That was the last one.
    bench.begin_in_vain();
    let out = bench.dial_only(101, &without_time);
    assert_eq!(out, [(1, Cause::MadeRoom)]);
}

/// It may be the one chance of this caller. The time of all of them is over.
#[test]
fn nobody_takes_a_place_while_something_can_come_of_a_line() {
    type Act = fn(&mut Bench, LegId);
    let replies: Act = |bench, leg| {
        bench.signal(SignalEvent::Trying { leg });
    };
    let refuses: Act = |bench, leg| {
        bench.refuses(leg, 404);
    };
    // What the lines do, how many milliseconds after they were called, and when somebody else gets
    // a place.
    let cases: [(&[(u64, Act)], u64); 5] = [
        (&[(0, refuses)], 0),
        (&[], 4000),
        (&[(1000, replies)], 16_000),
        (&[(1000, replies), (3000, refuses)], 3000),
        (&[(3900, replies)], 18_900),
    ];
    for (n, (acts, expected)) in cases.into_iter().enumerate() {
        let mut bench = Bench::with_lines(1);
        bench.four_wait(30);
        let lines = bench.begin();
        assert_eq!(lines.len(), 4);
        let mut after = 0;
        loop {
            for (_, act) in acts.iter().filter(|(when, _)| *when == after) {
                lines.iter().for_each(|leg| act(&mut bench, *leg));
            }
            let call = 100 + after;
            let out = bench.dial_only(call, &stranger(6));
            if out != [(call, Cause::Full)] {
                // If its line still has a call, that one ends as well.
                let callers = out.iter().filter(|(n, _)| *n != lines[0].n);
                assert!(callers.eq(&[(1, Cause::MadeRoom)]), "{out:?}");
                break;
            }
            bench.pass(REST);
            after += 100;
        }
        assert_eq!(after, expected, "case {n}");
    }
}

/// After ten minutes the time of a caller is there again, but only for their next call. This one
/// has lasted for so long because a line rang.
#[test]
fn a_long_call_gets_no_new_time() {
    let mut bench = Bench::with_lines(1);
    bench.four_wait(60);
    let lines = bench.begin();
    for leg in &lines {
        bench.signal(rings(*leg));
    }
    bench.pass(limits::SENTENCE_PROTECTED_WITHIN);
    assert_eq!(bench.dial_only(5, &stranger(6)), [(5, Cause::Full)]);
    bench.refuses(lines[0], 480);
    bench.ready(urgent(1));
    assert!(!bench.is_protected(1));
    assert_eq!(bench.dial_only(6, &stranger(6)), [(1, Cause::MadeRoom)]);
}

/// Although that one has begun to hear the sentence later.
#[test]
fn the_first_to_give_way_is_one_for_whom_nothing_more_is_tried() {
    let mut bench = Bench::with_lines(1);
    bench.four_wait(60);
    let lines = bench.begin();
    for leg in &lines {
        bench.signal(rings(*leg));
    }
    bench.gone(urgent(2), Gone::HungUp);
    bench.waits_for_a_line(5, &stranger(7));
    for _ in 0..25 {
        bench.pass(SECOND);
        bench.begin_in_vain();
    }
    bench.refuses(lines[0], 480);
    bench.ready(urgent(1));
    assert_eq!(bench.dial_only(6, &stranger(6)), [(1, Cause::MadeRoom)]);
    bench.begin_in_vain();
    assert_eq!(bench.dial_only(7, &stranger(8)), [(5, Cause::MadeRoom)]);
}

#[test]
fn without_a_free_leg_there_is_no_sentence() {
    let mut bench = Bench::new();
    bench.exchange.most_legs = 3;
    for n in 1..=3 {
        assert_eq!(bench.dial(n.into(), &at_home(n)), []);
    }
    assert_eq!(bench.dial_only(4, &stranger(1)), [(4, Cause::Full)]);
    // Whoever takes the place of an own call has the leg of that one.
    bench.gone(urgent(3), Gone::HungUp);
    assert_eq!(bench.dial(5, &at_home(1)), []);
    assert_eq!(bench.dial(6, &at_home(1)), [(1, Cause::MadeRoom)]);
    assert_eq!(bench.exchange.legs.len(), 3);
}

/// Nobody loses anything because something in the count is broken.
#[test]
fn without_the_counts_everybody_hears_it_whole() {
    let mut bench = Bench::new();
    let one = stranger(1);
    use_up(&mut bench, 1, &one);
    bench.exchange.breaks_the_count = 1;
    assert_eq!(bench.dial(10, &one), []);
    assert_eq!(bench.exchange.caught(), 1);
    assert!(bench.is_protected(10));
    bench.gone(urgent(10), Gone::HungUp);
    use_up(&mut bench, 20, &one);

    // Also when that comes as the sentence begins anew.
    assert_eq!(bench.dial(30, &one), []);
    assert!(!bench.is_protected(30));
    bench.exchange.breaks_the_count = 1;
    bench.ready(urgent(30));
    assert_eq!(bench.exchange.caught(), 2);
    assert!(bench.is_protected(30));
}
