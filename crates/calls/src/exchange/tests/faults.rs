//! What is left when something of ours breaks, and how the others find out what there is.

use super::*;

/// The first leg of a second call.
const A2: LegId = theirs(2);

fn urgent(leg: LegId) -> LegId {
    LegId {
        lane: Lane::Emergency,
        ..leg
    }
}

fn caller() -> Caller {
    Caller::Device(device("101", 1))
}

/// 101 talks with 102 in the lane for emergency calls, as it will be with a call to 000.
pub(super) fn emergency() -> Bench {
    let mut bench = Bench::new();
    bench.call_from(urgent(A), caller(), "102");
    bench.ours(urgent(B), U0);
    bench.now += Duration::from_secs(3);
    bench.answer(urgent(B));
    assert_eq!(bench.ours(urgent(A), T0).len(), 2);
    bench
}

/// The same after a step that broke. Nothing has ended.
fn pair() -> Bench {
    let mut bench = emergency();
    let leg = urgent(B);
    bench.exchange.fuse = Some(0);
    assert_eq!(bench.signal(SignalEvent::Rings { leg, early: None }), []);
    assert_eq!(bench.exchange.fuse, None);
    assert!(bench.exchange.calls.is_empty() && bench.exchange.timers.is_empty());
    assert_eq!(bench.exchange.legs.len(), 2);
    bench
}

/// What ends the legs of the second call as they are now.
fn ends_of_second(bench: &Bench, gone: Option<LegId>) -> Vec<Output> {
    let legs = bench.exchange.legs.values().filter(|known| known.call == 2);
    let mut out = Vec::new();
    for Known { leg, .. } in legs {
        if leg.in_signalling && Some(leg.id) != gone {
            out.push(end(leg.id, Cause::Broken));
        }
        if leg.in_sound {
            out.push(close(leg.id));
        }
    }
    out
}

/// Whatever the step is, and wherever in it something breaks.
#[test]
fn a_step_that_breaks_ends_its_call_and_no_other() {
    type Act = fn(&mut Bench) -> Vec<Output>;
    let second = ours(3);
    let steps: [(usize, Option<LegId>, Act); 11] = [
        (0, None, |bench| bench.call_from(A2, caller(), "103")),
        (1, None, |bench| bench.ours(ours(3), U0)),
        (2, None, |bench| {
            let (leg, early) = (ours(3), None);
            bench.signal(SignalEvent::Rings { leg, early })
        }),
        (3, None, |bench| bench.answer(ours(3))),
        (4, None, |bench| bench.ours(A2, T0)),
        (3, Some(A2), |bench| bench.gone(A2, Gone::HungUp)),
        (3, Some(second), |bench| {
            bench.refuse(ours(3), Refusal::Busy)
        }),
        (5, Some(second), |bench| bench.gone(ours(3), Gone::HungUp)),
        (3, None, |bench| bench.wait(30)),
        // What was agreed later, and what was not.
        (5, None, |bench| {
            let (leg, id, sdp) = (A2, OfferId { n: 1, ..T0 }, Some(sdp("hold")));
            bench.signal(SignalEvent::Offered { leg, id, sdp })
        }),
        (5, None, |bench| {
            let (leg, id, sdp) = (ours(3), T0, None);
            bench.signal(SignalEvent::Offered { leg, id, sdp })
        }),
    ];
    for (before, gone, step) in steps {
        for place in 0.. {
            let mut bench = Bench::talking();
            for (_, _, step) in &steps[..before] {
                step(&mut bench);
            }
            let mut expected = ends_of_second(&bench, gone);
            if before == 0 {
                expected.push(end(A2, Cause::Broken));
            }
            bench.exchange.fuse = Some(place);
            let out = step(&mut bench);
            if bench.exchange.fuse.is_some() {
                assert!(place >= 2, "step {before} breaks at its two ends at least");
                break;
            }

            let entries = out.iter().filter_map(|output| match output {
                Output::Journal(Store::Calls, entry) => Some(entry),
                _ => None,
            });
            let entries: Vec<_> = entries.collect();
            assert!(matches!(
                entries.last(),
                Some(Entry::Ended {
                    record,
                    why: Cause::Broken,
                    ..
                }) if *record == record_of(A2)
            ));
            assert_eq!(entries.len(), if before == 0 { 2 } else { 1 });
            assert_eq!(orders(out), expected, "step {before}, place {place}");

            // The counts are right at once, and the first call goes on.
            assert_eq!(bench.exchange.caught(), 1);
            let left: Vec<_> = bench.exchange.legs.keys().copied().collect();
            assert_eq!(left, [A, B]);
            assert_eq!(bench.exchange.calls.len(), 1);
            assert_eq!(bench.exchange.timers.len(), 1);
            for leg in [A2, ours(2), ours(3)] {
                assert_eq!(bench.answer(leg), []);
                assert_eq!(bench.gone(leg, Gone::HungUp), []);
                assert_eq!(bench.sound(SoundEvent::Failed { leg }), []);
            }
            assert_eq!(orders(bench.gone(A, Gone::HungUp)).len(), 3);
            assert!(bench.is_empty());
        }
    }
}

#[test]
fn a_new_site_that_breaks_a_call_ends_it() {
    for place in 0.. {
        let mut bench = Bench::ringing("103");
        let mut site = site();
        site.extensions[2].devices.truncate(1);
        bench.exchange.fuse = Some(place);
        let out = bench.handle(Input::Site(Arc::new(site)));
        if bench.exchange.fuse.is_some() {
            assert_eq!(place, 4, "both ends of the step, and two phones");
            break;
        }
        assert_eq!(bench.record(&out).3, Cause::Broken);
        assert_eq!(orders(out).len(), 8);
        assert!(bench.is_empty());
    }
}

/// Something breaks before anybody rings. Whoever has dialled hears of it at once, and everybody
/// else notices nothing.
#[test]
fn a_plan_that_breaks_ends_one_call() {
    let known = party("101", 1);
    // Before anything was found in the site, after all of it, and in the middle.
    for (place, number, who) in [
        (Some(0), "103", &link::Party::Stranger(WayIn::LocalNetwork)),
        (Some(1), "103", &known),
        (None, "*994", &known),
    ] {
        let mut bench = Bench::talking();
        bench.exchange.fuse = place;
        let out = bench.call_from(A2, caller(), number);
        assert_eq!(bench.exchange.fuse, None);
        let [
            ended,
            Output::Journal(Store::Calls, began),
            Output::Journal(Store::Calls, Entry::Ended { record, why, .. }),
        ] = &out[..]
        else {
            panic!("{out:?}");
        };
        assert_eq!(*ended, end(A2, Cause::Broken));
        let expected = Entry::Began {
            record: record_of(A2),
            from: who.clone(),
            dialled: Dialled::parse(number).unwrap(),
        };
        assert_eq!(*began, expected);
        assert_eq!((*record, *why), (record_of(A2), Cause::Broken));
        assert_eq!(bench.exchange.caught(), 1);

        // The two talk on, and the next call is as good as any.
        assert_eq!(bench.exchange.legs.len(), 2);
        let out = bench.call_from(theirs(3), caller(), "103");
        assert_eq!(orders(out).len(), 8);
        assert_eq!(orders(bench.gone(A, Gone::HungUp)).len(), 3);
        bench.gone(theirs(3), Gone::Cancelled);
        assert!(bench.is_empty());
    }
}

/// Whoever calls for help is not told that something has broken. Only the journal lacks the office.
#[test]
fn a_call_for_help_goes_on_when_nobody_finds_its_office() {
    let faults: [fn(&mut Bench); 3] = [
        |bench| bench.exchange.fuse = Some(0),
        |bench| bench.exchange.fuse = Some(1),
        |bench| {
            let out = bench.call_from(A2, caller(), "*995");
            assert_eq!(orders(out), [end(A2, Cause::NotFound)]);
        },
    ];
    for fault in faults {
        let mut bench = Bench::talking();
        fault(&mut bench);
        let address = Where::Direct([192, 168, 1, 1].into());
        assert_eq!(office_of_help(&mut bench, caller(), address), None);
        let office = office_of_help(&mut bench, caller(), address);
        assert_eq!(office, Some(OfficeId(1)));
        assert_eq!(bench.exchange.caught(), 1);
        // The others talk on.
        assert_eq!(bench.exchange.legs.len(), 2);
        assert_eq!(orders(bench.gone(A, Gone::HungUp)).len(), 3);
        assert!(bench.is_empty());
    }
}

#[test]
fn a_number_that_breaks_the_exchange() {
    let mut bench = Bench::talking();
    let out = bench.call_from(A2, caller(), "*990");
    let [
        Output::Journal(_, Entry::Began { record: began, .. }),
        ended,
        Output::Journal(_, Entry::Ended { record, why, .. }),
    ] = &out[..]
    else {
        panic!("{out:?}");
    };
    assert_eq!([began, record], [&record_of(A2); 2]);
    assert_eq!((ended, *why), (&end(A2, Cause::Broken), Cause::Broken));
    assert_eq!(bench.exchange.legs.len(), 2);
    // The next one is as good as any.
    let out = bench.call_from(theirs(3), caller(), "103");
    assert_eq!(orders(out).len(), 8);
}

#[test]
fn a_number_that_breaks_the_sound() {
    let mut bench = Bench::talking();
    let out = bench.call_from(A2, caller(), "*992");
    let fault = SoundOrder::Play {
        leg: A2,
        clips: Vec::new(),
        repeat: false,
    };
    assert_eq!(out.last(), Some(&Output::Sound(fault)));
    let out = bench.sound(SoundEvent::Failed { leg: A2 });
    assert_eq!(orders(out), [end(A2, Cause::Broken), close(A2)]);
    assert_eq!(bench.exchange.legs.len(), 2);
}

#[test]
fn an_emergency_call_that_breaks_stays_connected_until_someone_hangs_up() {
    let (a, b) = (urgent(A), urgent(B));
    let who = Some(party("102", 1));
    for (gone, other) in [(a, b), (b, a)] {
        let mut bench = pair();
        // Longer than an ordinary call can be.
        assert_eq!(bench.wait(limits::LONGEST_CALL.as_secs() + 1), []);
        let out = bench.gone(gone, Gone::HungUp);
        let mut expected = vec![close(gone), end(other, Cause::HungUp), close(other)];
        if other == a {
            expected.rotate_left(1);
        }
        let talked = u32::try_from(limits::LONGEST_CALL.as_secs() + 1).unwrap();
        assert_eq!(bench.record(&out), (who.clone(), 3, talked, Cause::HungUp));
        assert_eq!(orders(out), expected);
        assert!(bench.is_empty());
    }

    let all = |why| [end(a, why), close(a), end(b, why), close(b)];
    let mut bench = pair();
    let out = orders(bench.sound(SoundEvent::Failed { leg: b }));
    assert_eq!(out, all(Cause::Broken));
    assert!(bench.is_empty());

    let mut bench = pair();
    assert_eq!(orders(bench.handle(Input::Stop)), all(Cause::HungUp));
    assert!(bench.is_empty());
}

/// As long as there are any, nobody may start the engine again.
#[test]
fn the_legs_of_an_emergency_call_that_breaks_are_still_counted() {
    let count =
        |bench: &Bench| [Lane::Emergency, Lane::Ordinary].map(|lane| bench.exchange.legs(lane));
    for mut bench in [emergency(), pair()] {
        assert_eq!(count(&bench), [2, 0]);
        bench.call_from(A2, caller(), "103");
        assert_eq!(count(&bench), [2, 4]);
        bench.gone(urgent(B), Gone::HungUp);
        assert_eq!(count(&bench), [0, 4]);
        bench.gone(A2, Gone::Cancelled);
        assert_eq!(count(&bench), [0, 0]);
    }
}

#[test]
fn a_new_site_does_not_end_an_emergency_call() {
    let mut empty = site();
    empty.extensions.clear();
    let empty = Arc::new(empty);
    for mut bench in [emergency(), pair()] {
        assert_eq!(bench.handle(Input::Site(empty.clone())), []);
        assert_eq!(bench.exchange.legs.len(), 2);
        assert_eq!(orders(bench.gone(urgent(A), Gone::HungUp)).len(), 3);
        assert!(bench.is_empty());
    }
}

/// Someone hangs up, and just that breaks.
#[test]
fn an_emergency_call_that_breaks_at_its_end_is_over() {
    let (a, b) = (urgent(A), urgent(B));
    let mut bench = emergency();
    bench.exchange.fuse = Some(0);
    let out = orders(bench.gone(b, Gone::HungUp));
    assert_eq!(out, [end(a, Cause::Broken), close(a), close(b)]);
    assert!(bench.is_empty());

    let mut bench = emergency();
    bench.exchange.fuse = Some(0);
    let out = orders(bench.sound(SoundEvent::Failed { leg: a }));
    let all = |why| [end(a, why), close(a), end(b, why), close(b)];
    assert_eq!(out, all(Cause::Broken));
    assert!(bench.is_empty());

    let mut bench = emergency();
    bench.exchange.fuse = Some(0);
    assert_eq!(orders(bench.handle(Input::Stop)), all(Cause::HungUp));
    assert!(bench.is_empty());
}

/// Nobody can talk yet, so there is nothing to keep. The phone can dial again.
#[test]
fn an_emergency_call_that_breaks_before_an_answer_is_over() {
    let (a, b) = (urgent(A), urgent(B));
    let mut bench = Bench::new();
    bench.call_from(a, caller(), "102");
    bench.ours(b, U0);
    bench.answer(b);
    bench.exchange.fuse = Some(1);
    let out = orders(bench.ours(a, T0));
    let why = Cause::Broken;
    assert_eq!(out, [end(a, why), close(a), end(b, why), close(b)]);
    assert!(bench.is_empty());
}

#[test]
fn two_phones_without_a_call_get_nothing_new() {
    let mut bench = pair();
    let (leg, id) = (urgent(A), OfferId { n: 1, ..T0 });
    let sdp = Some(sdp("another offer"));
    let out = bench.signal(SignalEvent::Offered { leg, id, sdp });
    let why = Rejection::NotAcceptable;
    assert_eq!(out, [Output::Signal(SignalOrder::Reject { leg, id, why })]);
    assert_eq!(bench.answer(urgent(B)), []);
    assert_eq!(bench.ours(leg, id), []);
    assert_eq!(bench.exchange.legs.len(), 2);
}

fn check(lane: Lane, signalling: &[LegId], sound: &[LegId]) -> [Output; 2] {
    let (signalling, sound) = (signalling.into(), sound.into());
    [
        Output::Signal(SignalOrder::Check {
            lane,
            legs: signalling,
        }),
        Output::Sound(SoundOrder::Check { lane, legs: sound }),
    ]
}

#[test]
fn the_others_are_told_every_ten_seconds_which_legs_there_are() {
    let mut bench = Bench::talking();
    // One phone has refused already, one rings, and signalling has not heard of the last one yet.
    bench.call_from(A2, caller(), "103");
    for leg in [C, D] {
        bench.ours(leg, U0);
    }
    bench.signal(rings(D));
    bench.refuse(C, Refusal::Busy);
    let rest = ours(4);
    let ordinary = check(Lane::Ordinary, &[A, A2, B, D], &[A, A2, B, D, rest]);
    let expected = [check(Lane::Emergency, &[], &[]), ordinary];
    assert_eq!(bench.wait_and_check(9), []);
    assert_eq!(bench.wait_and_check(1), expected.concat());
    assert_eq!(bench.wait_and_check(0), []);
    assert_eq!(bench.wait_and_check(9), []);
    assert_eq!(bench.wait_and_check(1), expected.concat());

    // Once is enough, however long it took.
    let mut bench = pair();
    let legs = [urgent(A), urgent(B)];
    let expected = [
        check(Lane::Emergency, &legs, &legs),
        check(Lane::Ordinary, &[], &[]),
    ];
    assert_eq!(bench.wait_and_check(1000), expected.concat());
    assert_eq!(bench.wait_and_check(9), []);
    assert_eq!(bench.wait_and_check(1), expected.concat());

    bench.handle(Input::Stop);
    assert_eq!(bench.exchange.next_due(), None);
    assert_eq!(bench.wait_and_check(10), []);
    assert_eq!(bench.handle(Input::Due), []);
}
