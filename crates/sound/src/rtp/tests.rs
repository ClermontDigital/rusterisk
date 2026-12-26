use std::collections::HashSet;

use proptest::prelude::*;

use super::*;

const FRAME: Duration = Duration::from_millis(20);

fn header(sequence: u16, timestamp: u32, source: u32) -> Header {
    Header {
        marker: false,
        number: 8,
        sequence,
        timestamp,
        source,
    }
}

/// One phone that speaks and one that hears it.
struct Bench {
    now: Duration,
    incoming: Incoming,
    outgoing: Outgoing,
    codec: Codec,
}

impl Bench {
    fn new() -> Self {
        let now = Duration::from_secs(10);
        Self {
            now,
            incoming: Incoming::default(),
            // Both numbers begin again soon.
            outgoing: Outgoing::new(now, 0xffff, 65_530, u32::MAX - 500),
            codec: Codec::Pcma,
        }
    }

    /// 20 milliseconds of sound.
    fn pass(&mut self, sequence: u16, timestamp: u32, source: u32) -> Option<Header> {
        let header = header(sequence, timestamp, source);
        let (codec, sound) = (self.codec, 12..172);
        let ticks = codec.ticks(sound.len());
        let frame = Frame {
            place: self.incoming.take(self.now, &header, ticks)?,
            header,
            codec,
            sound,
        };
        self.outgoing.pass(self.now, &frame, 8)
    }

    /// The same, after the time that it takes to say it.
    fn next(&mut self, sequence: u16, timestamp: u32, source: u32) -> Option<Header> {
        self.now += FRAME;
        self.pass(sequence, timestamp, source)
    }
}

/// How far `new` is from `old`: numbers and timestamps.
fn from(old: Header, new: Header) -> (i16, i32) {
    assert_eq!(old.source, new.source);
    let sequence = new.sequence.wrapping_sub(old.sequence);
    let timestamp = new.timestamp.wrapping_sub(old.timestamp);
    (sequence.cast_signed(), timestamp.cast_signed())
}

#[test]
fn reads_what_is_in_a_packet() {
    let mut packet = vec![0x80, 0x88, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
    packet.extend(b"sound");
    let expected = Header {
        marker: true,
        number: 8,
        sequence: 0x0102,
        timestamp: 0x0304_0506,
        source: 0x0708_090a,
    };
    assert_eq!(Header::read(&packet), Some((expected, 12..17)));
    let (header, sound) = Header::read(&packet).unwrap();
    assert_eq!(header.write(&mut packet.clone(), &sound), Some(packet));
}

#[test]
fn takes_away_what_is_not_sound() {
    // Two other sources, an extension of one word, and three bytes at the end that fill it up.
    let mut packet = vec![0xb2, 8, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3];
    packet.extend([1; 8]);
    packet.extend([0xbe, 0xde, 0, 1, 2, 2, 2, 2]);
    packet.extend(b"sound");
    packet.extend([0, 0, 3]);
    let (read, sound) = Header::read(&packet).unwrap();
    assert_eq!(
        (read, &packet[sound.clone()]),
        (header(1, 2, 3), b"sound".as_slice())
    );
    let mut expected = vec![0x80, 8, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3];
    expected.extend(b"sound");
    assert_eq!(read.write(&mut packet, &sound), Some(expected));
}

#[test]
fn refuses_what_is_no_rtp() {
    let packet = |first: u8, second: u8, rest: &[u8]| {
        let mut packet = vec![first, second, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3];
        packet.extend(rest);
        Header::read(&packet).map(|(_, sound)| sound)
    };
    assert_eq!(packet(0x80, 8, &[]), Some(12..12));
    assert_eq!(Header::read(&[0x80, 8, 0, 1, 0, 0, 0, 2, 0, 0, 0]), None);
    // Other versions, as in STUN.
    for version in [0x00, 0x40, 0xc0] {
        assert_eq!(packet(version, 8, b"sound"), None);
    }
    // Reports.
    for kind in [192, 200, 201, 223] {
        assert_eq!(packet(0x80, kind, b"sound"), None);
    }
    assert_eq!(packet(0x80, 191, b"sound"), Some(12..17));
    assert_eq!(packet(0x80, 224, b"sound"), Some(12..17));
    // Shorter than it says: other sources, the extension, what fills it up.
    assert_eq!(packet(0x81, 8, &[0; 3]), None);
    assert_eq!(packet(0x90, 8, &[0; 3]), None);
    assert_eq!(packet(0x90, 8, &[0, 0, 0, 1, 0, 0, 0]), None);
    assert_eq!(packet(0xa0, 8, &[6]), None);
    assert_eq!(packet(0xa0, 8, &[0, 0, 9]), None);
    assert_eq!(packet(0xa0, 8, &[0, 0, 3]), Some(12..12));
}

#[test]
fn numbers_and_timestamps_are_our_own_and_go_on() {
    let mut bench = Bench::new();
    let first = bench.next(65_000, u32::MAX - 100, 7).unwrap();
    assert_eq!((first.source, first.sequence), (0xffff, 65_531));
    assert!(first.marker);
    let mut last = first;
    for n in 1..2000u16 {
        let sequence = 65_000u16.wrapping_add(n);
        let timestamp = (u32::MAX - 100).wrapping_add(160 * u32::from(n));
        let header = bench.next(sequence, timestamp, 7).unwrap();
        assert_eq!(from(last, header), (1, 160));
        assert!(!header.marker);
        last = header;
    }
}

#[test]
fn lost_late_and_doubled_packets() {
    let mut bench = Bench::new();
    let first = bench.next(100, 0, 7).unwrap();
    // 101 and 102 are not there yet, so there is a gap.
    let third = bench.next(103, 480, 7).unwrap();
    assert_eq!(from(first, third), (3, 480));
    let late = bench.next(101, 160, 7).unwrap();
    assert_eq!(from(first, late), (1, 160));
    // Each comes once.
    for (sequence, timestamp) in [(103, 480), (101, 160), (100, 0)] {
        assert_eq!(bench.next(sequence, timestamp, 7), None, "{sequence}");
    }
    // From before the first one, whose place is not ours.
    assert_eq!(bench.next(99, 0, 7), None);
    let next = bench.next(104, 640, 7).unwrap();
    assert_eq!(from(first, next), (4, 640));
    // As late as it can be, and too late.
    let next = bench.next(204, 640 + 16_000, 7).unwrap();
    assert_eq!(from(first, next), (104, 640 + 16_000));
    let next = bench.next(205, 640 + 16_160, 7).unwrap();
    assert_eq!(from(first, next), (105, 640 + 16_160));
    let late = bench.next(105, 800, 7).unwrap();
    assert_eq!(from(first, late), (5, 800));
    assert_eq!(bench.next(104, 640, 7), None);
    assert_eq!(bench.next(102, 320, 7), None);
}

#[test]
fn what_follows_a_late_packet() {
    let mut bench = Bench::new();
    bench.next(100, 0, 7).unwrap();
    let last = bench.next(102, 320, 7).unwrap();
    bench.now += FRAME;
    bench.pass(101, 160, 7).unwrap();
    // The place after the last one, not after the late one.
    let next = bench.pass(5000, 5000, 8).unwrap();
    assert_eq!(from(last, next), (1, 160));
}

#[test]
fn the_marker_of_the_phone_stays() {
    let mut bench = Bench::new();
    bench.next(100, 0, 7).unwrap();
    let marked = Header {
        marker: true,
        ..header(101, 160, 7)
    };
    let place = bench.incoming.take(bench.now, &marked, 160).unwrap();
    let frame = Frame {
        place,
        header: marked,
        codec: Codec::Pcma,
        sound: 12..172,
    };
    assert!(bench.outgoing.pass(bench.now, &frame, 8).unwrap().marker);
}

#[test]
fn a_phone_that_begins_again() {
    let mut bench = Bench::new();
    let mut last = bench.next(100, 0, 7).unwrap();
    let mut follows = |bench: &mut Bench, sequence, timestamp, source, expected| {
        let header = bench.pass(sequence, timestamp, source).unwrap();
        assert_eq!(from(last, header), expected);
        last = header;
        header.marker
    };
    // Another source, after a pause of half a second.
    bench.now += Duration::from_millis(500);
    assert!(follows(&mut bench, 9000, 77_777, 8, (1, 4000)));
    bench.now += FRAME;
    assert!(!follows(&mut bench, 9001, 77_937, 8, (1, 160)));
    // Another source at once. Its sound still comes after that of the last packet.
    assert!(follows(&mut bench, 5, 5, 9, (1, 160)));
    // The same source with timestamps from somewhere else.
    bench.now += FRAME;
    assert!(follows(&mut bench, 6, 1_000_000, 9, (1, 160)));
    // One from before that does not fit any more.
    assert_eq!(bench.pass(4, 0, 9), None);
    bench.now += FRAME;
    assert!(!follows(&mut bench, 8, 1_000_320, 9, (2, 320)));
    assert_eq!(bench.pass(7, 165, 9), None);
    // It stood still while the phone was on hold.
    bench.now += Duration::from_secs(60);
    assert!(follows(&mut bench, 9, 1_000_480, 9, (1, 480_000)));
}

#[test]
fn numbers_that_jump_take_two_in_a_row() {
    let mut bench = Bench::new();
    let first = bench.next(100, 0, 7).unwrap();
    // The farthest that still fits.
    let far = bench.next(3100, 160, 7).unwrap();
    assert_eq!(from(first, far), (3000, 160));
    assert_eq!(bench.next(6101, 320, 7), None);
    // Alone, it changes nothing.
    let next = bench.next(3101, 480, 7).unwrap();
    assert_eq!(from(first, next), (3001, 480));
    assert_eq!(bench.next(6102, 640, 7), None);
    assert_eq!(bench.next(3000, 640, 7), None);
    assert_eq!(bench.next(6104, 640, 7), None);
    let again = bench.next(6105, 800, 7).unwrap();
    assert!(again.marker);
    assert_eq!(from(next, again), (1, 4 * 160));
}

#[test]
fn a_pause_without_packets_stays_a_pause() {
    let mut bench = Bench::new();
    let first = bench.next(100, 0, 7).unwrap();
    // A phone that sends nothing in silence. Its timestamps go on.
    bench.now += Duration::from_secs(20);
    let next = bench.pass(101, 160_000, 7).unwrap();
    assert_eq!(from(first, next), (1, 160_000));
    assert!(!next.marker);
    // Three seconds in which nothing came through, and then all at once.
    bench.now += Duration::from_secs(3);
    for n in 1..=150 {
        let sequence = 101 + u16::try_from(n).unwrap();
        let burst = bench.pass(sequence, 160_000 + 160 * n, 7).unwrap();
        assert_eq!(from(next, burst).1, 160 * n.cast_signed());
    }
}

#[test]
fn digits_keep_the_timestamp_of_the_key() {
    let mut bench = Bench::new();
    let first = bench.next(1, 0, 7).unwrap();
    bench.codec = Codec::Digits;
    // Longer than the time after which sound counts as something new.
    for n in 2..400 {
        let digit = bench.next(n, 160, 7).unwrap();
        assert_eq!(from(first, digit).1, 160);
        assert!(!digit.marker);
    }
    bench.codec = Codec::Pcma;
    let next = bench.next(400, 399 * 160, 7).unwrap();
    assert_eq!(from(first, next), (399, 399 * 160));
    assert!(!next.marker);
}

/// Otherwise the other end would take one key for many, such as at a menu or at 000.
#[test]
fn a_key_with_a_source_of_its_own_is_one_key() {
    for sound_first in [true, false] {
        let mut bench = Bench::new();
        let mut last = None;
        let mut sent = |bench: &mut Bench, codec, sequence, timestamp, source| {
            bench.codec = codec;
            let header = bench.pass(sequence, timestamp, source).unwrap();
            let before = last.replace(header).unwrap_or(header);
            (from(before, header).0, header)
        };
        if sound_first {
            sent(&mut bench, Codec::Pcma, 100, 0, 7);
        }
        let mut keys = Vec::new();
        let mut sounds = Vec::new();
        // Two keys of 200 milliseconds each, and the phone goes on sending sound.
        for n in 1..=20_u16 {
            bench.now += FRAME;
            let pressed = if n <= 10 { 50_000 } else { 53_000 };
            let (next, key) = sent(&mut bench, Codec::Digits, 900 + n, pressed, 8);
            assert_eq!(next, i16::from(sound_first || n > 1));
            assert_eq!(key.marker, n == 1 || n == 11, "{n}");
            keys.push(key);
            let at = u32::from(n) * 160;
            let (next, sound) = sent(&mut bench, Codec::Pcma, 100 + n, at, 7);
            assert_eq!(next, 1);
            sounds.push(sound);
        }
        let (one, two) = keys.split_at(10);
        for keys in [one, two] {
            for key in keys {
                assert_eq!(from(keys[0], *key).1, 0);
            }
        }
        assert!(from(one[9], two[0]).1 >= 10 * 160);
        // The sound goes on in its own time.
        for (n, sound) in sounds.iter().enumerate() {
            assert_eq!(from(sounds[0], *sound).1, 160 * i32::try_from(n).unwrap());
        }
    }
}

#[test]
fn another_speaker_goes_on_where_the_last_one_stopped() {
    let mut bench = Bench::new();
    bench.next(100, 0, 7).unwrap();
    bench.next(101, 160, 7).unwrap();
    let last = bench.next(103, 480, 7).unwrap();
    let mut other = std::mem::take(&mut bench.incoming);
    // It has been speaking for a while, but not to this phone.
    bench.outgoing.change_speaker();
    let quiet = header(499, 0, 5);
    bench.incoming.take(bench.now, &quiet, 160).unwrap();
    let first = bench.next(501, 320, 5).unwrap();
    assert!(first.marker);
    assert_eq!(from(last, first), (1, 160));
    // The packet before is late, and its place is taken.
    assert_eq!(bench.next(500, 160, 5), None);

    // The first one again. Only what it says from now on.
    std::mem::swap(&mut bench.incoming, &mut other);
    bench.outgoing.change_speaker();
    let back = bench.next(107, 1120, 7).unwrap();
    assert_eq!(from(first, back), (1, 320));
    assert_eq!(bench.next(102, 320, 7), None);
}

#[test]
fn reports_count_what_came() {
    let mut incoming = Incoming::default();
    let start = Duration::from_secs(1);
    assert_eq!(incoming.report(start), None);
    // From before the first one, so it does not count.
    incoming.take(start, &header(65_500, 0, 7), 160).unwrap();
    assert_eq!(incoming.take(start, &header(65_499, 0, 7), 160), None);
    // Every fourth one is lost, and the last one is late by 10 milliseconds.
    for n in (1..100u16).filter(|n| n % 4 != 1) {
        let late = Duration::from_millis(if n == 99 { 10 } else { 0 });
        let header = header(65_500u16.wrapping_add(n), 160 * u32::from(n), 7);
        let now = start + FRAME * u32::from(n) + late;
        incoming.take(now, &header, 160).unwrap();
        assert_eq!(incoming.take(now, &header, 160), None);
    }
    let expected = Heard {
        source: 7,
        lost_lately: 64,
        lost: 25,
        highest: 65_599,
        jitter: 5,
        clock: None,
    };
    assert_eq!(incoming.report(start), Some(expected));
    // Nothing since then.
    let expected = Heard {
        lost_lately: 0,
        ..expected
    };
    assert_eq!(incoming.report(start), Some(expected));

    // The clock counts only if it is of the one that speaks.
    let clock = |source| Clock { source, middle: 99 };
    incoming.take_clock(start, clock(8));
    assert_eq!(incoming.report(start), Some(expected));
    incoming.take_clock(start, clock(7));
    let later = start + Duration::from_secs(2);
    let clock = Some((99, Duration::from_secs(2)));
    assert_eq!(incoming.report(later), Some(Heard { clock, ..expected }));

    // Another source begins from the start.
    incoming.take(later, &header(5, 0, 9), 160).unwrap();
    let heard = incoming.report(later).unwrap();
    assert_eq!((heard.source, heard.lost, heard.highest), (9, 0, 5));
}

#[test]
fn reports_count_what_we_sent() {
    let mut bench = Bench::new();
    assert_eq!(bench.outgoing.report(bench.now), None);
    bench.next(1, 0, 7).unwrap();
    let last = bench.next(2, 160, 7).unwrap();
    let expected = Sent {
        timestamp: last.timestamp.wrapping_add(8000),
        packets: 2,
        bytes: 320,
    };
    let later = bench.now + Duration::from_secs(1);
    assert_eq!(bench.outgoing.report(later), Some(expected));
}

/// What a network and a phone do to a stream.
#[derive(Debug, Clone)]
enum Trouble {
    None,
    Lost,
    Doubled,
    Late,
    Pause(u16),
    NewSource(u32, u16, u32),
    NewTimestamp(u32),
    NewSpeaker,
}

fn trouble() -> impl Strategy<Value = Trouble> {
    prop_oneof![
        20 => Just(Trouble::None),
        2 => Just(Trouble::Lost),
        2 => Just(Trouble::Doubled),
        2 => Just(Trouble::Late),
        1 => any::<u16>().prop_map(Trouble::Pause),
        1 => any::<(u32, u16, u32)>().prop_map(|(a, b, c)| Trouble::NewSource(a, b, c)),
        1 => any::<u32>().prop_map(Trouble::NewTimestamp),
        1 => Just(Trouble::NewSpeaker),
    ]
}

proptest! {
    #[test]
    fn any_bytes_are_read_or_refused(bytes in prop::collection::vec(any::<u8>(), 0..200)) {
        if let Some((header, sound)) = Header::read(&bytes) {
            let content = bytes[sound.clone()].to_vec();
            let packet = header.write(&mut bytes.clone(), &sound).unwrap();
            let (again, place) = Header::read(&packet).unwrap();
            prop_assert_eq!(again, header);
            prop_assert_eq!(&packet[place], content);
        }
    }

    #[test]
    fn any_numbers_are_taken(packets in prop::collection::vec(
        (any::<u16>(), any::<u32>(), 0..2u32, any::<bool>(), any::<u32>()), 0..200,
    )) {
        let mut bench = Bench::new();
        for (sequence, timestamp, source, is_sound, pause) in packets {
            bench.codec = if is_sound { Codec::Pcma } else { Codec::Digits };
            bench.now += Duration::from_millis(pause.into());
            bench.pass(sequence, timestamp, source);
            bench.incoming.report(bench.now);
            bench.outgoing.report(bench.now);
        }
    }

    /// Whatever happens on the way, a phone hears one stream: no number twice, each new packet
    /// after the last one, and timestamps that follow the time.
    #[test]
    fn one_stream(troubles in prop::collection::vec(trouble(), 1..400)) {
        let mut bench = Bench::new();
        let (mut source, mut sequence, mut timestamp) = (1, 65_400u16, u32::MAX - 9_000);
        let mut late = Vec::new();
        let mut seen = HashSet::new();
        let mut newest: Option<(Header, Duration)> = None;
        for trouble in troubles {
            bench.now += FRAME;
            sequence = sequence.wrapping_add(1);
            timestamp = timestamp.wrapping_add(160);
            match trouble {
                Trouble::Pause(milliseconds) => {
                    bench.now += Duration::from_millis(milliseconds.into());
                    timestamp = timestamp.wrapping_add(u32::from(milliseconds) * 8);
                }
                Trouble::NewSource(a, b, c) => (source, sequence, timestamp) = (a, b, c),
                Trouble::NewTimestamp(new) => timestamp = new,
                Trouble::NewSpeaker => bench.outgoing.change_speaker(),
                _ => {}
            }
            let packet = (sequence, timestamp, source);
            if matches!(trouble, Trouble::Lost) {
                continue;
            }
            if matches!(trouble, Trouble::Late) {
                late.push(packet);
                continue;
            }
            let passed = bench.pass(sequence, timestamp, source);
            // A phone that begins again with a number that it has just had is not told apart.
            let Some(header) = passed else { continue };
            prop_assert!(seen.insert(header.sequence));
            if let Some((before, at)) = newest {
                let (sequence, timestamp) = from(before, header);
                prop_assert!((1..=420).contains(&sequence), "{}", sequence);
                let passed = ticks(bench.now - at).cast_signed();
                prop_assert!((timestamp - passed).abs() <= 40_000, "{} {}", timestamp, passed);
            }
            newest = Some((header, bench.now));
            if matches!(trouble, Trouble::Doubled) {
                prop_assert_eq!(bench.pass(sequence, timestamp, source), None);
            }
            // Late ones come after the next packet. They fill their own place or are not heard. One
            // of another source is taken for a new beginning, and that does no harm either.
            for (sequence, timestamp, old) in late.drain(..) {
                let Some(header) = bench.pass(sequence, timestamp, old) else { continue };
                prop_assert!(seen.insert(header.sequence));
                if old == source {
                    prop_assert!(from(newest.unwrap().0, header).0 < 0);
                } else {
                    prop_assert!((1..=420).contains(&from(newest.unwrap().0, header).0));
                    newest = Some((header, bench.now));
                }
            }
        }
    }
}
