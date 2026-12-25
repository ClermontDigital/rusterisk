//! When the exchange hears that a phone sends nothing, and that it sends again.

use types::limits::{EMERGENCY_QUIET_BEFORE_ASKING, QUIET_BEFORE_ASKING};

use super::*;

const SECOND: Duration = Duration::from_secs(1);

/// One phone that has called us, and that has our answer.
fn caller(leg: LegId, more: &str) -> Bench {
    let mut bench = Bench::new([10000]);
    bench.open(leg, A_IP);
    bench.take_offer(leg, &(sdp(A_IP, 5004, "8") + more));
    bench.ours(leg, THEIRS, None);
    bench
}

/// What the exchange hears during this time, and when.
fn told(bench: &mut Bench, time: Duration) -> Vec<(Duration, SoundEvent)> {
    let end = bench.now + time;
    let mut told = Vec::new();
    while let Some(due) = bench.sound.next_due().filter(|due| *due <= end) {
        bench.now = due;
        let now = bench.now();
        bench.sound.due(now, &mut bench.out);
        let events = std::mem::take(&mut bench.out.events);
        told.extend(events.into_iter().map(|event| (due, event)));
    }
    bench.now = end;
    told
}

/// What the exchange hears when this comes.
fn say(bench: &mut Bench, port: u16, from: &str, packet: &[u8]) -> Vec<SoundEvent> {
    let (now, mut packet) = (bench.now(), packet.to_vec());
    let from = from.parse().unwrap();
    let Bench { sound, out, .. } = bench;
    sound.received(now, port, from, &mut packet, out);
    std::mem::take(&mut out.events)
}

#[test]
fn as_long_as_it_is_quiet_it_is_told_again() {
    for (lane, long) in [
        (Lane::Ordinary, QUIET_BEFORE_ASKING),
        (Lane::Emergency, EMERGENCY_QUIET_BEFORE_ASKING),
    ] {
        let leg = numbered(lane, 1);
        let mut bench = Bench::new([10000]);
        bench.open(leg, A_IP);
        bench.take_offer(leg, &sdp(A_IP, 5004, "8"));
        // While it rings, nothing has to come.
        assert_eq!(told(&mut bench, long * 3), []);
        bench.ours(leg, THEIRS, None);

        let since = bench.now;
        let quiet = |n: u32| (since + long * n, SoundEvent::Quiet { leg, since });
        assert_eq!(told(&mut bench, long - SECOND / 10), []);
        assert_eq!(told(&mut bench, SECOND / 10), [quiet(1)]);
        assert_eq!(told(&mut bench, long * 2), [quiet(2), quiet(3)]);
    }
}

#[test]
fn only_the_first_packet_is_told() {
    let mut bench = caller(A, "");
    let first = || SoundEvent::FirstSound { leg: A };
    let packet = |n| rtp(8, n, u32::from(n) * 160, 1, &[1; 160]);
    let since = bench.now;
    let quiet = |since| (since + SECOND * 60, SoundEvent::Quiet { leg: A, since });
    assert_eq!(told(&mut bench, SECOND * 70), [quiet(since)]);
    assert_eq!(say(&mut bench, 10000, A_AT, &packet(1)), [first()]);
    for n in 2..100 {
        assert_eq!(told(&mut bench, PACKET), []);
        assert_eq!(say(&mut bench, 10000, A_AT, &packet(n)), []);
    }
    // From the last one on, and not from the time when it was asked before.
    let since = bench.now;
    assert_eq!(told(&mut bench, SECOND * 60), [quiet(since)]);
    assert_eq!(say(&mut bench, 10000, A_AT, &packet(100)), [first()]);
}

#[test]
fn whatever_a_phone_sends_is_sound() {
    let silence = [0xd5; 160];
    // On hold it can go on as well.
    for more in ["", "a=sendonly\r\n", "a=inactive\r\n"] {
        for packet in [
            rtp(8, 1, 0, 1, &silence),
            // Comfort noise and a key, which nobody has agreed on.
            rtp(13, 1, 0, 1, &[70]),
            rtp(101, 1, 0, 1, &[5, 10, 0, 1]),
            rtp(8, 1, 0, 1, &[]),
        ] {
            let mut bench = caller(A, more);
            assert_eq!(told(&mut bench, SECOND * 59), []);
            let first = [SoundEvent::FirstSound { leg: A }];
            assert_eq!(say(&mut bench, 10000, A_AT, &packet), first, "{more}");
            let since = bench.now;
            let quiet = (since + SECOND * 60, SoundEvent::Quiet { leg: A, since });
            assert_eq!(told(&mut bench, SECOND * 60), [quiet], "{more}");
        }
    }
}

/// With the microphone off or on hold, some phones send only reports. Those are no sound, but they
/// show that the phone is there.
#[test]
fn a_phone_that_sends_only_reports_is_not_quiet() {
    let from_a_sender = [&[0x80, 200, 0, 6][..], &[0; 24]].concat();
    let from_a_receiver = [0x80, 201, 0, 1, 0, 0, 0, 1];
    for packet in [&from_a_sender[..], &from_a_receiver] {
        for more in ["", "a=sendonly\r\n", "a=inactive\r\n"] {
            let mut bench = caller(A, more);
            let report = |bench: &mut Bench| say(bench, 10001, "192.168.1.20:5005", packet);
            for _ in 0..100 {
                assert_eq!(told(&mut bench, SECOND * 59), [], "{more}");
                assert_eq!(report(&mut bench), [], "{more}");
            }
            let quiet = |since| (since + SECOND * 60, SoundEvent::Quiet { leg: A, since });
            let since = bench.now;
            assert_eq!(told(&mut bench, SECOND * 30), [], "{more}");
            // Not from there, even if it has the same address.
            assert_eq!(say(&mut bench, 10001, "192.168.1.20:7777", packet), []);
            assert_eq!(told(&mut bench, SECOND * 60), [quiet(since)], "{more}");
            // It is there again, and only sound is told.
            assert_eq!(report(&mut bench), [], "{more}");
            let since = bench.now;
            assert_eq!(told(&mut bench, SECOND * 90), [quiet(since)], "{more}");
            let first = [SoundEvent::FirstSound { leg: A }];
            let sound = rtp(8, 1, 0, 1, b"1");
            assert_eq!(say(&mut bench, 10000, A_AT, &sound), first, "{more}");
        }
    }
}

#[test]
fn what_is_no_sound_of_this_phone_does_not_count() {
    let mut bench = caller(A, "");
    let since = bench.now;
    let good = rtp(8, 1, 0, 1, b"1");
    let report = [0x80, 201, 0, 1, 0, 0, 0, 1];
    for (port, from, packet) in [
        (10000, C_AT, &good[..]),
        (10000, A_AT, &b"hello"[..]),
        (10001, "192.168.1.40:6001", &report[..]),
        (10001, "192.168.1.20:5005", &b"hello"[..]),
    ] {
        assert_eq!(told(&mut bench, SECOND), []);
        assert_eq!(say(&mut bench, port, from, packet), []);
    }
    // Another round does not begin it anew either.
    let offer = take_offer(A, their(1), &sdp(A_IP, 5004, "8"));
    assert_eq!(bench.order(offer), []);
    bench.ours(A, their(1), None);
    let quiet = (since + SECOND * 60, SoundEvent::Quiet { leg: A, since });
    assert_eq!(told(&mut bench, SECOND * 60), [quiet]);
}
