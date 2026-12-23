use proptest::prelude::*;
use types::Timestamp;

use super::*;

const US: (u32, u64) = (0x0102_0304, 0xabcd);

fn at(wall: &str) -> Now {
    Now {
        since_start: Duration::from_secs(1),
        wall: wall.parse().unwrap(),
    }
}

fn sent() -> Sent {
    Sent {
        timestamp: 0x1111_2222,
        packets: 3,
        bytes: 480,
    }
}

fn heard() -> Heard {
    Heard {
        source: 0x0a0b_0c0d,
        lost_lately: 64,
        lost: 5,
        highest: 0x1_0007,
        jitter: 9,
        clock: Some((0xaabb_ccdd, Duration::from_millis(1500))),
    }
}

/// `name` is 16 characters, and the list ends with two zeros.
fn description() -> Vec<u8> {
    let head = [0x81, 202, 0, 6, 1, 2, 3, 4, 1, 16];
    [&head, b"000000000000abcd".as_slice(), &[0, 0]].concat()
}

#[test]
fn a_report_of_someone_who_speaks_and_hears() {
    // Half a second after 1970 began.
    let now = at("1970-01-01T00:00:00.5Z");
    let packet = write(now, US, Some(sent()), Some(heard()), true);
    let mut expected = vec![
        0x81, 200, 0, 12, 1, 2, 3, 4, // From us.
        0x83, 0xaa, 0x7e, 0x80, 0x80, 0, 0, 0, // The clock.
        0x11, 0x11, 0x22, 0x22, 0, 0, 0, 3, 0, 0, 1, 0xe0, // What we sent.
        0x0a, 0x0b, 0x0c, 0x0d, 64, 0, 0, 5, 0, 1, 0, 7, 0, 0, 0, 9, // What we heard.
        0xaa, 0xbb, 0xcc, 0xdd, 0, 1, 0x80, 0, // Their clock, 1.5 seconds ago.
    ];
    expected.extend(description());
    expected.extend([0x81, 203, 0, 1, 1, 2, 3, 4]);
    assert_eq!(packet, expected);
}

#[test]
fn a_report_without_sound() {
    let packet = write(at("2026-01-01T00:00:00Z"), US, None, None, false);
    let mut expected = vec![0x80, 201, 0, 1, 1, 2, 3, 4];
    expected.extend(description());
    assert_eq!(packet, expected);
}

#[test]
fn large_numbers_fit() {
    let heard = Heard {
        lost: u64::MAX,
        highest: u64::MAX,
        jitter: u64::MAX,
        ..heard()
    };
    for wall in [Timestamp::MIN, Timestamp::MAX] {
        let now = Now {
            since_start: Duration::MAX,
            wall,
        };
        let packet = write(now, US, None, Some(heard), false);
        assert_eq!(packet[12..16], [64, 0x7f, 0xff, 0xff]);
    }
}

#[test]
fn reports_are_spread() {
    assert_eq!(wait(0), Duration::from_millis(2500));
    assert_eq!(wait(u16::MAX), Duration::from_millis(7500));
}

#[test]
fn reading_the_clock() {
    let now = at("1970-01-01T00:00:00.5Z");
    let clock = Clock {
        source: US.0,
        middle: 0x7e80_8000,
    };
    let packet = write(now, US, Some(sent()), Some(heard()), true);
    assert_eq!(read(&packet), Some(Some(clock)));
    let packet = write(now, US, None, Some(heard()), false);
    assert_eq!(read(&packet), Some(None));

    let good = write(now, US, Some(sent()), None, false);
    for (what, packet) in [
        ("nothing", vec![]),
        ("a description first", description()),
        ("not the whole one", good[..good.len() - 1].to_vec()),
        ("something behind it", [good.as_slice(), &[0; 4]].concat()),
        ("another version", [&[0x40], &good[1..]].concat()),
        (
            "a report that is too short",
            vec![0x80, 200, 0, 1, 1, 2, 3, 4],
        ),
    ] {
        assert_eq!(read(&packet), None, "{what}");
    }
}

proptest! {
    #[test]
    fn any_bytes_are_read_or_refused(
        bytes in prop::collection::vec(any::<u8>(), 0..200),
        kind in 199..205u8,
        words in 0..60u8,
    ) {
        let _ = read(&bytes);
        let head = [0x80, kind, 0, words];
        let _ = read(&[&head, bytes.as_slice()].concat());
    }
}
