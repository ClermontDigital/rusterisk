//! Somebody leaves a message.

use super::*;
use crate::clip::{bytes, recording};

const SECOND: Duration = Duration::from_secs(1);
const READY: SoundEvent = SoundEvent::Ready { leg: A };
const PLAYED: SoundEvent = SoundEvent::Played { leg: A };
const TAKE: SoundOrder = SoundOrder::TakeMessage { leg: A };

/// One phone that has called, and that has our answer.
fn caller(formats: &str) -> Bench {
    let mut bench = Bench::new([10000]);
    bench.open(A, A_IP);
    bench.take_offer(A, &sdp(A_IP, 5004, formats));
    bench.ours(A, THEIRS, None);
    bench
}

/// The same after the tone.
fn after_the_tone(formats: &str) -> Bench {
    let mut bench = caller(formats);
    assert_eq!(bench.order(TAKE), [READY]);
    bench.listen(SECOND);
    assert_eq!(std::mem::take(&mut bench.out.events), [PLAYED]);
    bench
}

/// What came of one packet of A: where its sound is, and which keys were pressed.
fn says(bench: &mut Bench, packet: &[u8]) -> (Vec<Recorded>, Vec<u8>) {
    let (now, from) = (bench.now(), A_AT.parse().unwrap());
    let mut packet = packet.to_vec();
    let sound = &mut bench.sound;
    sound.received(now, 10000, from, &mut packet, &mut bench.out);
    assert_eq!(bench.out.packets, []);
    let events = std::mem::take(&mut bench.out.events).into_iter();
    let keys = events.filter_map(|event| match event {
        SoundEvent::Digit { leg: A, digit } => Some(digit),
        SoundEvent::FirstSound { leg: A } => None,
        other => panic!("{other:?}"),
    });
    (std::mem::take(&mut bench.out.recorded), keys.collect())
}

/// Where the sound of this packet is in the message.
fn place(bench: &mut Bench, sequence: u16, timestamp: u32, source: u32) -> Option<u32> {
    let packet = rtp(8, sequence, timestamp, source, &[1; 160]);
    let (recorded, keys) = says(bench, &packet);
    assert_eq!(keys, []);
    assert!(recorded.len() < 2);
    recorded.first().map(|it| {
        assert_eq!((it.leg, &it.sound), (A, &vec![1; 160]));
        it.at
    })
}

#[test]
fn whoever_calls_hears_the_tone_and_then_leaves_a_message() {
    for (formats, codec) in [("8 101", Codec::Pcma), ("0", Codec::Pcmu)] {
        let mut bench = caller(formats);
        assert_eq!(bench.order(TAKE), [READY]);
        // Before the tone is over, nothing belongs in the message.
        let number = u8::from(codec == Codec::Pcma) * 8;
        let packet = rtp(number, 1, 160, 1, &[1; 160]);
        assert_eq!(says(&mut bench, &packet), (vec![], vec![]));

        let heard = bench.listen(SECOND);
        let mut tone = recording(Clip::Tone).unwrap().0.to_vec();
        let converter = Converter::new(Codec::Pcma, codec).unwrap();
        converter.convert(&mut tone);
        let sound = clips::in_a_row(&heard);
        assert!(sound.ends_with(&tone), "{formats}");
        assert_eq!(std::mem::take(&mut bench.out.events), [PLAYED]);

        // Whatever the phone speaks, it is written down in A-law.
        let packet = rtp(number, 2, 320, 1, &[1; 160]);
        let (recorded, keys) = says(&mut bench, &packet);
        let mut expected = vec![1; 160];
        let converter = Converter::new(codec, Codec::Pcma).unwrap();
        converter.convert(&mut expected);
        assert_eq!((recorded.len(), keys), (1, vec![]));
        assert_eq!((recorded[0].leg, &recorded[0].sound), (A, &expected));
        // The phone hears nothing more from us.
        assert_eq!(bench.listen(SECOND), []);
    }
}

#[test]
fn each_packet_has_its_place() {
    let mut bench = after_the_tone("8");
    let first = place(&mut bench, 10, 5000, 1).unwrap();
    assert!(first <= bytes(SECOND) as u32, "{first}");
    // One is late, and one is missing.
    for (sequence, after) in [(12, 320), (11, 160), (14, 640)] {
        let at = place(&mut bench, sequence, 5000 + after, 1);
        assert_eq!(at, Some(first + after));
    }
    // It came twice.
    assert_eq!(place(&mut bench, 14, 5640, 1), None);
    // The phone has not sent anything while nobody spoke.
    bench.listen(SECOND * 3);
    let at = place(&mut bench, 15, 5000 + 3 * 8000, 1);
    assert_eq!(at, Some(first + 3 * 8000));
    // It begins anew with other numbers, such as after a change of the call.
    bench.listen(SECOND * 2);
    let at = place(&mut bench, 900, 77, 2).unwrap();
    assert!(at.abs_diff(first + 5 * 8000) <= 8, "{at}");
    let next = place(&mut bench, 901, 77 + 160, 2);
    assert_eq!(next, Some(at + 160));
}

/// The phone writes the timestamps, and a message is not longer than it took.
#[test]
fn timestamps_that_leave_the_time_do_not_count() {
    let mut bench = after_the_tone("8");
    let first = place(&mut bench, 1, 0, 1).unwrap();
    bench.listen(PACKET);
    for (n, leap) in [(2, 8 * 3600 * 8000), (3, 0), (4, u32::MAX / 2)] {
        let at = place(&mut bench, n, leap, 1);
        assert_eq!(at, Some(first + 160), "{leap}");
    }
}

#[test]
fn a_key_counts_once_each_time_that_it_is_pressed() {
    let mut bench = caller("8 101");
    let key = |sequence, timestamp, event| rtp(101, sequence, timestamp, 1, &[event, 10, 0, 160]);
    assert_eq!(bench.order(TAKE), [READY]);
    assert_eq!(says(&mut bench, &key(1, 0, 11)), (vec![], vec![]));
    bench.listen(SECOND);
    assert_eq!(std::mem::take(&mut bench.out.events), [PLAYED]);
    let mut pressed = Vec::new();
    // The last packet of a key comes three times, and no key has the number 200.
    for (sequence, timestamp, event) in [
        (2, 800, 5),
        (3, 800, 5),
        (4, 800, 5),
        (5, 1600, 5),
        (6, 2400, 200),
        (7, 3200, 11),
        (8, 4000, 0),
    ] {
        let (recorded, keys) = says(&mut bench, &key(sequence, timestamp, event));
        assert_eq!(recorded, []);
        pressed.extend(keys);
    }
    assert_eq!(pressed, b"55#0");
}

/// Some phones send nothing at all until then.
#[test]
fn whoever_begins_with_a_key_is_heard_first() {
    let mut bench = after_the_tone("8 101");
    let (now, from) = (bench.now(), A_AT.parse().unwrap());
    let mut packet = rtp(101, 1, 0, 1, &[5, 10, 0, 160]);
    let sound = &mut bench.sound;
    sound.received(now, 10000, from, &mut packet, &mut bench.out);
    let digit = SoundEvent::Digit {
        leg: A,
        digit: b'5',
    };
    let first = SoundEvent::FirstSound { leg: A };
    assert_eq!(std::mem::take(&mut bench.out.events), [first, digit]);
}

/// In a call, keys are for the other phone and nobody else learns of them.
#[test]
fn without_a_message_nothing_is_recorded() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8 101", "8 101");
    bench.packet(10000, A_AT, &rtp(8, 1, 0, 1, &[1; 160]));
    bench.packet(10000, A_AT, &rtp(101, 2, 160, 1, &[5, 10, 0, 160]));
    assert_eq!(bench.out.recorded, []);

    let mut bench = caller("8");
    assert_eq!(
        says(&mut bench, &rtp(8, 1, 0, 1, &[1; 160])),
        (vec![], vec![])
    );
}

#[test]
fn nobody_can_leave_one_in_a_call_or_in_one_for_help() {
    let mut bench = Bench::new([10000, 10002]);
    bench.call("8", "8");
    assert_eq!(bench.order(TAKE), [SoundEvent::Failed { leg: A }]);

    let mut bench = Bench::new([10000]);
    let leg = LegId {
        lane: Lane::Emergency,
        ..A
    };
    bench.open(leg, A_IP);
    bench.take_offer(leg, &sdp(A_IP, 5004, "8"));
    bench.ours(leg, THEIRS, None);
    // Such a call goes on whatever the exchange gets wrong.
    assert_eq!(bench.order(SoundOrder::TakeMessage { leg }), []);
    assert_eq!(bench.listen(SECOND), []);
    let mut packet = rtp(8, 1, 0, 1, &[1; 160]);
    let (now, from) = (bench.now(), A_AT.parse().unwrap());
    let sound = &mut bench.sound;
    sound.received(now, 10000, from, &mut packet, &mut bench.out);
    assert_eq!(bench.out.events, [SoundEvent::FirstSound { leg }]);
    assert_eq!(bench.out.recorded, []);
}

/// Somebody takes the call after all, and talks to whoever has called.
#[test]
fn in_a_call_it_is_no_message_any_more() {
    let mut bench = Bench::new([10000, 10002]);
    bench.open(A, A_IP);
    bench.take_offer(A, &sdp(A_IP, 5004, "8"));
    bench.ours(A, THEIRS, None);
    assert_eq!(bench.order(TAKE), [READY]);
    bench.listen(SECOND);
    assert_eq!(std::mem::take(&mut bench.out.events), [PLAYED]);
    assert!(place(&mut bench, 1, 0, 1).is_some());
    bench.open(B, B_IP);
    bench.make_offer(B, A);
    bench.take_answer(B, &sdp(B_IP, 6000, "8"));
    bench.join(A, B);
    bench.hear_each_other(5004, 6000);
    assert_eq!(bench.out.recorded, []);
}

/// Whoever holds the call says nothing meanwhile, and then goes on.
#[test]
fn a_message_goes_on_after_a_hold() {
    let mut bench = after_the_tone("8");
    let first = place(&mut bench, 1, 0, 1).unwrap();
    let hold = sdp(A_IP, 5004, "8") + "a=inactive\r\n";
    let back = sdp(A_IP, 5004, "8");
    assert_eq!(bench.order(take_offer(A, their(1), &hold)), []);
    bench.ours(A, their(1), None);
    assert_eq!(place(&mut bench, 2, 160, 1), None);
    bench.listen(SECOND);
    assert_eq!(bench.order(take_offer(A, their(2), &back)), []);
    bench.ours(A, their(2), None);
    let at = place(&mut bench, 3, 8000, 1);
    assert_eq!(at, Some(first + 8000));
}
