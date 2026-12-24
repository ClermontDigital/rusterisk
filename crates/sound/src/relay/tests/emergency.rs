//! What is different in an emergency call.

use std::ops::Range;

use super::*;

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
    for clips in [vec![], vec![Clip::Hold]] {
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

/// Each order, and each one after each other one, for the phone that calls and for the one that is
/// called.
#[test]
fn whatever_is_ordered_an_emergency_call_keeps_its_sound() {
    let both = |legs| [(legs, 0), (legs, 1)];
    let said = [(A_IP, 5004), (B_IP, 6000)];
    let mut ended = 0;
    for (legs, which) in [both([A, B]), both([CALLER, LINE])].concat() {
        let leg = legs[which];
        let orders = orders(leg, legs[1 - which], said[which]);
        let pairs = orders.iter().flat_map(|first| {
            let second = orders.iter().map(Some).chain([None]);
            second.map(move |second| (first, second))
        });
        for (first, second) in pairs {
            let mut bench = Bench::new([10000, 10002]);
            bench.call_between(legs, "8", "8");
            let mut events = bench.order(first.clone());
            events.extend(second.into_iter().flat_map(|it| bench.order(it.clone())));
            let has_failed = events.contains(&SoundEvent::Failed { leg });
            assert_eq!(bench.sound.legs.contains_key(&leg), !has_failed);
            if leg.lane == Lane::Ordinary {
                ended += usize::from(has_failed);
                continue;
            }
            assert!(!has_failed, "{first:?} {second:?}");
            let packet = rtp(8, 1, 0, 1, b"1");
            for (port, from, to) in [(10000, A_AT, B_AT), (10002, B_AT, A_AT)] {
                let heard: Vec<String> = bench
                    .packet(port, from, &packet)
                    .iter()
                    .map(|(_, to, _)| to.to_string())
                    .collect();
                assert_eq!(heard, [to], "{first:?} {second:?}");
            }
        }
    }
    assert!(ended > 0);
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

/// There is no sound yet that could go on, and the exchange has to know.
#[test]
fn before_anything_is_agreed_such_an_order_ends_the_leg() {
    let mut bench = Bench::new([10000]);
    bench.open(CALLER, A_IP);
    let offer = sdp(A_IP, 5004, "8");
    bench.take_offer(CALLER, &offer);
    let events = bench.order(take_answer(CALLER, THEIRS, &offer));
    assert_eq!(events, [SoundEvent::Failed { leg: CALLER }]);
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
        (260, 0, 200),
        (70, 0, 10),
        (70, 5, 10),
        (70, 60, 10),
        (61, 0, 1),
    ] {
        let mut bench = Bench::new((0..ports).map(|n| 10000 + 2 * n));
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
        let mut bench = Bench::new((0..ports).map(|n| 10000 + 2 * n));
        let opened = open_all(&mut bench, Lane::Ordinary, 0..100);
        assert_eq!(opened, u64::from(ports));
        bench.close(numbered(Lane::Ordinary, 0));
        assert_eq!(open_all(&mut bench, Lane::Emergency, 0..100), 1);
    }
}
