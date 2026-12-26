//! What is different in an emergency call.

use std::{
    ops::Range,
    slice,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use tracing::{
    Event, Level, Metadata, Subscriber,
    span::{Attributes, Id, Record},
    subscriber::{set_global_default, with_default},
};

use super::{clips::in_a_row, *};
use crate::clip::recording;

const CALLER: LegId = in_emergency(Maker::Signalling);
const LINE: LegId = in_emergency(Maker::Exchange);

const fn in_emergency(maker: Maker) -> LegId {
    let lane = Lane::Emergency;
    LegId { maker, lane, n: 1 }
}

/// Every order about this leg but the one that closes it.
fn orders(leg: LegId, other: LegId, said: (&str, u16)) -> Vec<SoundOrder> {
    let kind = SoundKind::App { browser_at: None };
    let (lane, legs) = (leg.lane, vec![]);
    let mut orders = vec![
        open(leg, said.0),
        SoundOrder::Open {
            leg,
            kind,
            wait: true,
        },
        SoundOrder::Join { a: leg, b: other },
        SoundOrder::Join { a: leg, b: leg },
        // Nobody knows that one.
        SoundOrder::Join { a: C, b: leg },
        // They are too young to be forgotten.
        SoundOrder::Check { lane, legs },
        SoundOrder::Silence { leg },
        SoundOrder::Apart { leg },
        SoundOrder::Start { leg },
    ];
    // Without a clip it is a fault, which ends in a panic. The other one does not exist yet.
    for clips in [vec![], vec![Clip::Closed]] {
        let repeat = true;
        orders.push(SoundOrder::Play { leg, clips, repeat });
    }
    for id in [their(0), their(1), their(2), our(0), our(1), our(2)] {
        for like in [None, Some(other)] {
            orders.push(SoundOrder::MakeOffer { leg, id, like });
            orders.push(SoundOrder::MakeAnswer { leg, id, like });
        }
        let [good, useless] = ["8", "18"].map(|formats| sdp(said.0, said.1, formats));
        for sdp in [good.as_str(), &useless, "hello"] {
            orders.push(take_offer(leg, id, sdp));
            orders.push(take_answer(leg, id, sdp));
        }
        orders.push(SoundOrder::Withdraw { leg, id });
    }
    orders
}

/// Where the sound of each side goes to, the caller first.
fn heard(bench: &mut Bench, n: u16) -> [Vec<String>; 2] {
    let packet = rtp(8, n, u32::from(n) * 160, 1, b"1");
    [(10000, A_AT), (10002, B_AT)].map(|(port, from)| {
        let heard = bench.packet(port, from, &packet);
        heard.iter().map(|(_, to, _)| to.to_string()).collect()
    })
}

/// After these orders, a caller whose line has gone hears the sentence on, without a gap.
fn hears_the_sentence_on(orders: &[&SoundOrder]) {
    let mut bench = Bench::new([10000, 10002]);
    bench.call_between([CALLER, LINE], "8", "8");
    // So there is no silence in front of the first word.
    bench.hear_each_other(5004, 6000);
    bench.close(LINE);
    let ready = SoundEvent::Ready { leg: CALLER };
    let sentence = SoundOrder::Play {
        leg: CALLER,
        clips: vec![Clip::NoEmergency],
        repeat: true,
    };
    assert_eq!(bench.order(sentence), slice::from_ref(&ready));
    let mut heard = bench.listen(PACKET * 2);
    for order in orders {
        let events = bench.order((*order).clone());
        let has_failed = events.contains(&SoundEvent::Failed { leg: CALLER });
        assert!(!has_failed && !events.contains(&ready), "{orders:?}");
        heard.extend(bench.listen(PACKET * 2));
    }
    assert_eq!(bench.out.events, [], "{orders:?}");
    assert_eq!(heard.len(), 2 + 2 * orders.len(), "{orders:?}");
    let (sentence, _) = recording(Clip::NoEmergency).unwrap();
    assert!(sentence.starts_with(&in_a_row(&heard)), "{orders:?}");
}

/// The caller calls a line, and that is where the other phone is otherwise.
fn call_a_line(bench: &mut Bench) {
    bench.open(CALLER, A_IP);
    bench.take_offer(CALLER, &sdp(A_IP, 5004, "8"));
    let line = SoundOrder::Open {
        leg: LINE,
        kind: SoundKind::Trunk {
            networks: vec![B_IP.parse().unwrap()],
            emergency: true,
            inside: true,
        },
        wait: false,
    };
    assert_eq!(bench.order(line), []);
    bench.make_offer(LINE, CALLER);
    let answer = take_answer(LINE, OURS, &sdp(B_IP, 6000, "8"));
    let (leg, id) = (LINE, OURS);
    assert_eq!(bench.order(answer), [SoundEvent::Agreed { leg, id }]);
    bench.make_answer(CALLER, LINE);
    bench.join(CALLER, LINE);
}

/// Each order, and each one after each other one, for the phone that calls and for the phone or the
/// line that is called. After that, it can still go on hold and come back.
#[test]
fn whatever_is_ordered_an_emergency_call_keeps_its_sound() {
    let both = |legs, is_line| [(legs, 0, is_line), (legs, 1, is_line)];
    let said = [(A_IP, 5004), (B_IP, 6000)];
    let mut ended = 0;
    let calls = [
        both([A, B], false),
        both([CALLER, LINE], false),
        both([CALLER, LINE], true),
    ];
    for (legs, which, is_line) in calls.concat() {
        let leg = legs[which];
        let orders = orders(leg, legs[1 - which], said[which]);
        let pairs = orders.iter().flat_map(|first| {
            let second = orders.iter().map(Some).chain([None]);
            second.map(move |second| (first, second))
        });
        for (first, second) in pairs {
            let mut bench = Bench::new([10000, 10002]);
            if is_line {
                call_a_line(&mut bench);
            } else {
                bench.call_between(legs, "8", "8");
            }
            let mut events = bench.order(first.clone());
            events.extend(second.into_iter().flat_map(|it| bench.order(it.clone())));
            let has_failed = events.contains(&SoundEvent::Failed { leg });
            assert_eq!(bench.sound.legs.contains_key(&leg), !has_failed);
            if leg.lane == Lane::Ordinary {
                ended += usize::from(has_failed);
                continue;
            }
            assert!(!has_failed, "{first:?} {second:?}");
            let both = [vec![B_AT.to_string()], vec![A_AT.to_string()]];
            assert_eq!(heard(&mut bench, 1), both, "{first:?} {second:?}");

            let ((address, port), like) = (said[which], Some(legs[1 - which]));
            let mut on_hold = both.clone();
            on_hold[1 - which].clear();
            for (n, more, expected) in [(10, "a=sendonly\r\n", on_hold), (11, "", both)] {
                let offer = sdp(address, port, "8") + more;
                let events = bench.order(take_offer(leg, their(n), &offer));
                assert_eq!(events, [], "{first:?} {second:?}");
                bench.ours(leg, their(n), like);
                let heard = heard(&mut bench, n as u16);
                assert_eq!(heard, expected, "{first:?} {second:?}");
            }
        }
    }
    assert!(ended > 0);

    let mut orders = orders(CALLER, LINE, said[0]);
    orders.retain(|order| !matches!(order, SoundOrder::Silence { .. }));
    for first in &orders {
        hears_the_sentence_on(&[first]);
        for second in &orders {
            hears_the_sentence_on(&[first, second]);
        }
    }
}

#[test]
fn an_emergency_call_goes_on_as_long_as_the_exchange_knows_it() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call_between([CALLER, LINE], "8", "8");
    let check = |legs: &[LegId]| SoundOrder::Check {
        lane: Lane::Emergency,
        legs: legs.to_vec(),
    };
    // Until then its list can be older than the call.
    bench.now += KNOWN_AFTER;
    assert_eq!(bench.order(check(&[])), []);
    bench.hear_each_other(5004, 6000);
    assert_eq!(bench.order(check(&[LINE, CALLER])), []);
    bench.hear_each_other(5004, 6000);
    assert_eq!(bench.order(check(&[])), []);
    assert!(bench.is_empty());
}

#[test]
fn an_order_that_does_not_fit_is_told_and_changes_nothing() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call_between([CALLER, LINE], "8", "8");
    let elsewhere = sdp(A_IP, 7000, "8");
    let (leg, like) = (CALLER, None);
    let make_answer = |id| SoundOrder::MakeAnswer { leg, id, like };
    for (id, order) in [
        (THEIRS, take_offer(CALLER, THEIRS, &elsewhere)),
        (THEIRS, take_answer(CALLER, THEIRS, &elsewhere)),
        (their(1), make_answer(their(1))),
        (their(1), take_answer(CALLER, their(1), &elsewhere)),
        (OURS, take_offer(CALLER, OURS, &elsewhere)),
    ] {
        let told = unusable(CALLER, id, Unusable::Malformed);
        assert_eq!(bench.order(order), told);
        bench.hear_each_other(5004, 6000);
    }
    // The next one that fits counts.
    assert_eq!(bench.order(take_offer(CALLER, their(1), &elsewhere)), []);
    bench.ours(CALLER, their(1), Some(LINE));
    bench.hear_each_other(7000, 6000);
    // It stays as well, although there is one before it that could go on.
    let again = take_offer(CALLER, their(1), &sdp(A_IP, 7100, "8"));
    let told = unusable(CALLER, their(1), Unusable::Malformed);
    assert_eq!(bench.order(again), told);
    bench.hear_each_other(7000, 6000);
}

#[test]
fn a_round_that_is_taken_back_makes_room_for_the_next_one() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call_between([CALLER, LINE], "8", "8");
    let (leg, id) = (CALLER, their(1));
    let offer = take_offer(leg, id, &sdp(A_IP, 7000, "8"));
    assert_eq!(bench.order(offer), []);
    assert_eq!(bench.order(SoundOrder::Withdraw { leg, id }), []);
    bench.hear_each_other(5004, 6000);
    // This time we begin.
    bench.ours(leg, OURS, None);
    let answer = take_answer(leg, OURS, &sdp(A_IP, 7100, "8"));
    assert_eq!(bench.order(answer), []);
    bench.hear_each_other(7100, 6000);
}

#[test]
fn the_last_offer_of_the_phone_counts_and_until_then_what_was_agreed() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call_between([CALLER, LINE], "8", "8");
    let at = |port| sdp(A_IP, port, "8");
    let offer = |n, port| take_offer(CALLER, their(n), &at(port));
    // Nobody answers the first one of the phone, nor ours.
    assert_eq!(bench.order(offer(1, 7000)), []);
    assert_eq!(bench.order(offer(2, 7100)), []);
    bench.hear_each_other(5004, 6000);
    bench.ours(CALLER, their(2), Some(LINE));
    bench.hear_each_other(7100, 6000);
    bench.ours(CALLER, OURS, None);
    assert_eq!(bench.order(offer(3, 7200)), []);
    bench.hear_each_other(7100, 6000);
    bench.ours(CALLER, their(3), Some(LINE));
    bench.hear_each_other(7200, 6000);

    // Only what is new can be the last.
    let does_not_fit = |id| unusable(CALLER, id, Unusable::Malformed);
    assert_eq!(bench.order(offer(3, 7300)), does_not_fit(their(3)));
    // We do not begin a round while ours is open.
    bench.ours(CALLER, our(1), None);
    let next = make(CALLER, our(2), None);
    assert_eq!(bench.order(next), does_not_fit(our(2)));
    bench.hear_each_other(7200, 6000);
    // A phone may begin without an offer. Then it wants ours, and answers that.
    bench.late_offer(CALLER, their(4), LINE);
    assert_eq!(bench.order(take_answer(CALLER, their(4), &at(7400))), []);
    bench.hear_each_other(7400, 6000);
}

/// Counts the errors in the log.
struct Errors(Arc<AtomicUsize>);

impl Subscriber for Errors {
    fn enabled(&self, line: &Metadata<'_>) -> bool {
        *line.level() == Level::ERROR
    }

    fn event(&self, _: &Event<'_>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    // Nobody here uses spans.

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

fn errors_of(run: impl FnOnce()) -> usize {
    // While there is only one log, `tracing` asks the thread that comes to a line first whether
    // anybody reads it. In a test without a log that is a no, and it counts for good and for all.
    let _ = set_global_default(Errors(Arc::default()));
    let errors = Arc::new(AtomicUsize::new(0));
    with_default(Errors(Arc::clone(&errors)), run);
    errors.load(Ordering::Relaxed)
}

/// Signalling never lets one through, so without this line nobody would look for the reason.
#[test]
fn an_offer_in_an_open_round_is_an_error_in_the_log_once_for_each_call() {
    let offer = |n| take_offer(CALLER, their(n), &sdp(A_IP, 7000, "8"));
    for _ in 0..2 {
        let mut bench = Bench::new([10000, 10002]);
        let errors = errors_of(|| {
            bench.call_between([CALLER, LINE], "8", "8");
            // One after the other, as it should be.
            for n in 1..4 {
                assert_eq!(bench.order(offer(n)), []);
                bench.ours(CALLER, their(n), Some(LINE));
            }
            assert_eq!(bench.order(offer(4)), []);
        });
        assert_eq!(errors, 0);
        let errors = errors_of(|| assert_eq!(bench.order(offer(5)), []));
        assert_eq!(errors, 1);
        let errors = errors_of(|| {
            for n in 6..9 {
                assert_eq!(bench.order(offer(n)), []);
            }
        });
        assert_eq!(errors, 0);
    }
}

/// The exchange can ask for our answer before it hears that nobody can use the offer.
#[test]
fn a_round_that_nobody_can_use_needs_no_answer() {
    let (good, no_codec) = (sdp(A_IP, 5004, "8"), sdp(A_IP, 5004, "18"));
    let long = too_long_to_answer();
    let (first, bad, next) = (their(0), their(1), their(2));
    let look = |leg, has_agreed, offer: &str| {
        let mut bench = Bench::new([10000]);
        bench.open(leg, A_IP);
        if has_agreed {
            assert_eq!(bench.order(take_offer(leg, first, &good)), []);
            bench.ours(leg, first, None);
        }
        let answer = || make(leg, bad, None);
        let mut events = Vec::new();
        let errors = errors_of(|| {
            for order in [take_offer(leg, bad, offer), answer(), answer()] {
                events.extend(bench.order(order));
            }
        });
        let is_told = matches!(events[..], [SoundEvent::Unusable { id, .. }] if id == bad);
        assert!(is_told && errors == 0, "{errors} {events:?}");
        assert_eq!(bench.sound.legs[&leg].has_agreed(), has_agreed);

        // Once another round has begun, it is a mistake.
        assert_eq!(bench.order(take_offer(leg, next, &good)), []);
        let errors = errors_of(|| events = bench.order(answer()));
        let told = match has_agreed && leg == CALLER {
            true => unusable(leg, bad, Unusable::Malformed),
            false => [SoundEvent::Failed { leg }],
        };
        assert_eq!((errors, events), (1, told.to_vec()));
    };
    for offer in ["hello", &no_codec, &long] {
        for has_agreed in [false, true] {
            look(A, has_agreed, offer);
            look(CALLER, has_agreed, offer);
        }
    }
}

/// Whoever calls dials again. Only in a call for help is that too much to ask.
#[test]
fn in_an_ordinary_call_a_second_offer_in_an_open_round_ends_the_leg() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8", "8");
    let offer = |n| take_offer(A, their(n), &sdp(A_IP, 7000, "8"));
    assert_eq!(bench.order(offer(1)), []);
    bench.hear_each_other(5004, 6000);
    assert_eq!(bench.order(offer(2)), [SoundEvent::Failed { leg: A }]);
}

/// There is no sound yet that could go on, and the exchange has to know.
#[test]
fn before_anything_is_agreed_such_an_order_ends_the_leg() {
    let offer = sdp(A_IP, 5004, "8");
    for order in [
        take_answer(CALLER, THEIRS, &offer),
        take_offer(CALLER, their(1), &offer),
    ] {
        let mut bench = Bench::new([10000]);
        bench.open(CALLER, A_IP);
        bench.take_offer(CALLER, &offer);
        assert_eq!(bench.order(order), [SoundEvent::Failed { leg: CALLER }]);
    }
}

#[test]
fn an_answer_that_nobody_can_send_is_not_agreed() {
    let mut bench = Bench::new([10000]);
    bench.open(CALLER, A_IP);
    bench.take_offer(CALLER, &too_long_to_answer());
    let events = bench.order(make(CALLER, THEIRS, None));
    let malformed = |id| unusable(CALLER, id, Unusable::Malformed);
    assert_eq!(events, malformed(THEIRS));
    assert!(!bench.sound.legs[&CALLER].has_agreed());
    // The same later leaves what was agreed.
    let good = sdp(A_IP, 5004, "8");
    assert_eq!(bench.order(take_offer(CALLER, their(1), &good)), []);
    bench.ours(CALLER, their(1), None);
    let long = take_offer(CALLER, their(2), &too_long_to_answer());
    assert_eq!(bench.order(long), []);
    let events = bench.order(make(CALLER, their(2), None));
    assert_eq!(events, malformed(their(2)));
    assert!(bench.sound.legs[&CALLER].has_agreed());
}

/// How many of these legs get a port.
fn open_all(bench: &mut Bench, lane: Lane, legs: Range<u64>) -> u64 {
    let mut opened = 0;
    for leg in legs.map(|n| numbered(lane, n)) {
        if bench.order(open(leg, A_IP)).is_empty() {
            opened += 1;
        } else {
            bench.close(leg);
        }
    }
    opened
}

#[test]
fn sixty_legs_of_emergency_calls_have_a_port_of_their_own() {
    let (ordinary, emergency) = (Lane::Ordinary, Lane::Emergency);
    for (ports, before, expected) in [
        // More than there can be, so that each limit has to hold by itself.
        (600, 0, 200),
        (260, 0, 200),
        (70, 0, 10),
        (70, 5, 10),
        (70, 60, 10),
        (61, 0, 1),
    ] {
        let numbers: Vec<_> = (0..ports).map(|n| 10000 + 2 * n).collect();
        let room = [ordinary, emergency].map(|lane| Sound::room(&numbers, lane));
        assert_eq!(room, [expected as usize, 60]);
        let mut bench = Bench::new(numbers);
        assert_eq!(open_all(&mut bench, emergency, 0..before), before);
        assert_eq!(open_all(&mut bench, ordinary, 0..300), expected, "{ports}");
        assert_eq!(open_all(&mut bench, emergency, before..100), 60 - before);
        // Whoever goes makes room for one of the same kind.
        bench.close(numbered(emergency, 0));
        assert_eq!(open_all(&mut bench, ordinary, 300..400), 0);
        assert_eq!(open_all(&mut bench, emergency, 100..200), 1);
        bench.close(numbered(ordinary, 0));
        assert_eq!(open_all(&mut bench, ordinary, 300..400), 1);
    }
}

#[test]
fn with_the_few_ports_of_a_test_all_calls_share_them() {
    for ports in [2, 60] {
        let numbers: Vec<_> = (0..ports).map(|n| 10000 + 2 * n).collect();
        let room = [Lane::Ordinary, Lane::Emergency].map(|lane| Sound::room(&numbers, lane));
        assert_eq!(room, [usize::from(ports); 2]);
        let mut bench = Bench::new(numbers);
        let opened = open_all(&mut bench, Lane::Ordinary, 0..100);
        assert_eq!(opened, u64::from(ports));
        bench.close(numbered(Lane::Ordinary, 0));
        assert_eq!(open_all(&mut bench, Lane::Emergency, 0..100), 1);
    }
}
