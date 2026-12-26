//! Legs that only one side knows, and steps that panic.

use super::*;

#[test]
fn legs_that_only_one_side_knows() {
    let mut bench = Bench::new([10000, 10002, 10004]);
    let failed = |leg| SoundEvent::Failed { leg };
    let check = |legs: &[LegId]| SoundOrder::Check {
        lane: Lane::Ordinary,
        legs: legs.to_vec(),
    };
    let emergency = numbered(Lane::Emergency, 1);
    bench.call("8", "8");
    bench.open(emergency, C_IP);
    // We have lost one that the exchange still has.
    assert_eq!(bench.order(check(&[A, C, B])), [failed(C)]);
    // After five seconds it must know all of ours.
    bench.now += KNOWN_AFTER;
    assert_eq!(bench.order(check(&[])), []);
    bench.hear_each_other(5004, 6000);
    assert_eq!(bench.order(check(&[B, A])), []);
    bench.hear_each_other(5004, 6000);

    assert_eq!(bench.out.packets, []);
    assert_eq!(bench.order(check(&[A])), []);
    let goodbye = std::mem::take(&mut bench.out.packets);
    assert_eq!((goodbye[0].0, goodbye.len()), (10003, 1));
    assert_eq!(bench.sound.legs[&A].joined, None);
    assert_eq!(bench.sound.ports.free, [10002]);

    // One that has failed only has its port. The exchange may have missed that.
    bench.order(SoundOrder::Apart { leg: A });
    assert_eq!(bench.order(check(&[A])), [failed(A)]);
    assert_eq!(bench.order(check(&[])), []);
    assert_eq!(bench.sound.ports.free, [10002, 10000]);

    // Emergency calls have a list of their own.
    assert!(bench.sound.legs.contains_key(&emergency));
    let (lane, legs) = (Lane::Emergency, vec![]);
    assert_eq!(bench.order(SoundOrder::Check { lane, legs }), []);
    assert!(bench.is_empty());
}

/// Two phones that have both called us, and hear each other.
fn join_callers(bench: &mut Bench, callers: [(LegId, &str); 2]) {
    for (leg, address) in callers {
        bench.open(leg, address);
        bench.take_offer(leg, &sdp(address, 6000, "8"));
        bench.ours(leg, THEIRS, None);
    }
    bench.join(callers[0].0, callers[1].0);
}

#[test]
fn a_panic_ends_one_call() {
    let mut bench = Bench::new([10000, 10002, 10004, 10006]);
    let failed = |leg| SoundEvent::Failed { leg };
    bench.call("8", "8");
    let d = leg(Maker::Exchange, 3);
    join_callers(&mut bench, [(C, C_IP), (d, "192.168.1.50")]);
    bench.hear_each_other(5004, 6000);

    // What was there before the step stays, and nothing of the step itself.
    let packet: Packet = (10004, C_AT.parse().unwrap(), vec![1]);
    let ready = SoundEvent::Ready { leg: C };
    bench.out.packets.push(packet.clone());
    bench.out.events.push(ready.clone());
    let Bench { sound, out, .. } = &mut bench;
    let done = sound.step::<()>(A, Some(B), out, |a, b, out| {
        a.joined = Some(C);
        b.unwrap().report_at = Duration::MAX;
        out.packets.push((10000, A_AT.parse().unwrap(), vec![2]));
        out.events.push(SoundEvent::Ready { leg: A });
        panic!("on purpose");
    });
    assert_eq!(done, None);
    assert_eq!(std::mem::take(&mut bench.out.packets), [packet]);
    let events = std::mem::take(&mut bench.out.events);
    assert_eq!(events, [ready, failed(A), failed(B)]);

    // Nothing is left of them but their ports.
    assert_eq!((bench.sound.legs.len(), bench.sound.timers.len()), (2, 2));
    let sound = rtp(8, 9000, 0, 1, b"1");
    assert_eq!(bench.packet(10000, A_AT, &sound), []);
    assert_eq!(bench.packet(10002, B_AT, &sound), []);
    assert_eq!(bench.sound.ports.free, []);
    assert_eq!((bench.close(A), bench.close(B)), (vec![], vec![]));
    assert_eq!(bench.sound.ports.free, [10000, 10002]);
    // The other call does not notice.
    let to = bench.heard(10004, C_AT, &sound).to;
    assert_eq!(to, "192.168.1.50:6000");
    assert_eq!(bench.heard(10006, &to, &sound).to, C_AT);
}

#[test]
fn a_panic_about_one_phone_leaves_the_other_one_alone() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8", "8");
    bench.hear_each_other(5004, 6000);
    let Bench { sound, out, .. } = &mut bench;
    let done = sound.step::<()>(A, None, out, |_, _, _| panic!("on purpose"));
    assert_eq!(done, None);
    let events = std::mem::take(&mut bench.out.events);
    assert_eq!(events, [SoundEvent::Failed { leg: A }]);
    assert_eq!(bench.sound.legs[&B].joined, None);
    assert_eq!(bench.packet(10002, B_AT, &rtp(8, 9000, 0, 1, b"1")), []);
}

#[test]
fn a_fault_that_was_ordered() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8", "8");
    let (leg, clips, repeat) = (B, vec![], false);
    let fault = SoundOrder::Play { leg, clips, repeat };
    let failed = [B, A].map(|leg| SoundEvent::Failed { leg });
    assert_eq!(bench.order(fault.clone()), failed);
    assert_eq!(bench.order(fault), []);
}

/// Nobody has ordered this step, only the clock.
#[test]
fn a_panic_in_a_report_that_is_due() {
    let sound = |sequence| rtp(8, sequence, 0, 1, b"1");
    for lane in [Lane::Ordinary, Lane::Emergency] {
        let mut bench = Bench::new([10000, 10002, 10004, 10006]);
        let [a, b] = [1, 2].map(|n| numbered(lane, n));
        let [c, d] = [3, 4].map(|n| numbered(Lane::Ordinary, n));
        join_callers(&mut bench, [(a, A_IP), (b, B_IP)]);
        join_callers(&mut bench, [(c, C_IP), (d, "192.168.1.50")]);
        bench.hear_each_other(6000, 6000);
        let to = bench.heard(10004, C_AT, &sound(1)).to;
        assert_eq!(bench.heard(10006, &to, &sound(1)).to, C_AT);

        bench.sound.legs.get_mut(&a).unwrap().is_faulty = true;
        // By then all of them are due.
        bench.now += Duration::from_secs(20);
        let now = bench.now();
        bench.sound.due(now, &mut bench.out);
        let reports = std::mem::take(&mut bench.out.packets);
        let from: HashSet<u16> = reports.iter().map(|(port, ..)| *port).collect();
        assert_eq!(from, HashSet::from([10003, 10005, 10007]), "{lane:?}");
        let events = std::mem::take(&mut bench.out.events);
        // The other call does not notice.
        assert_eq!(bench.heard(10004, C_AT, &sound(2)).to, to);
        if lane == Lane::Ordinary {
            assert_eq!(events, [SoundEvent::Failed { leg: a }]);
            assert_eq!(bench.sound.timers.len(), 3);
            continue;
        }
        // The call for help goes on, and so do its reports when they can be made again.
        let since = Duration::from_millis(1020);
        assert_eq!(events, [a, b].map(|leg| SoundEvent::Quiet { leg, since }));
        bench.hear_each_other(6000, 6000);
        bench.sound.legs.get_mut(&a).unwrap().is_faulty = false;
        bench.now += Duration::from_secs(20);
        let now = bench.now();
        bench.sound.due(now, &mut bench.out);
        assert!(bench.out.packets.iter().any(|(port, ..)| *port == 10001));
        assert_eq!(bench.sound.timers.len(), 4);
    }
}

#[test]
fn an_emergency_call_goes_on_after_a_panic() {
    // Both of its legs, also if only one of them has been in it from the start.
    for lanes in [
        [Lane::Emergency, Lane::Emergency],
        [Lane::Emergency, Lane::Ordinary],
        [Lane::Ordinary, Lane::Emergency],
    ] {
        goes_on_after_a_panic(lanes);
    }
}

fn goes_on_after_a_panic(lanes: [Lane; 2]) {
    let mut bench = Bench::new([10000, 10002]);
    let [caller, trunk] = lanes.map(|lane| numbered(lane, 1));
    let trunk = LegId { n: 2, ..trunk };
    join_callers(&mut bench, [(caller, A_IP), (trunk, B_IP)]);
    bench.hear_each_other(6000, 6000);
    let Bench { sound, out, .. } = &mut bench;
    let done = sound.step::<()>(caller, Some(trunk), out, |_, _, out| {
        out.events.push(SoundEvent::Ready { leg: caller });
        panic!("on purpose");
    });
    assert_eq!(done, None);
    assert_eq!(bench.out, Out::default());
    bench.hear_each_other(6000, 6000);

    // A round is over, as if the phone had said something that we cannot use.
    let offer = Sdp::new(sdp(A_IP, 7000, "8")).unwrap();
    let id = their(1);
    let Bench { sound, out, .. } = &mut bench;
    sound.round(caller, id, Some(trunk), out, |leg, _| {
        leg.take_offer(id, &offer, None).unwrap();
        leg.make_answer(id, None).unwrap();
        panic!("on purpose");
    });
    let events = std::mem::take(&mut bench.out.events);
    assert_eq!(events, unusable(caller, id, Unusable::Malformed));
    assert_eq!(bench.order(make(caller, id, Some(trunk))), []);
    bench.hear_each_other(6000, 6000);

    // What was agreed in it before the step stays.
    let id = their(2);
    assert_eq!(bench.order(take_offer(caller, id, offer.as_str())), []);
    bench.ours(caller, id, Some(trunk));
    bench.hear_each_other(7000, 6000);
    let Bench { sound, out, .. } = &mut bench;
    sound.round(caller, id, Some(trunk), out, |_, _| panic!("on purpose"));
    let events = std::mem::take(&mut bench.out.events);
    assert_eq!(events, unusable(caller, id, Unusable::Malformed));
    bench.hear_each_other(7000, 6000);
    bench.report();
    assert_eq!(bench.sound.timers.len(), 2);
}
