use proptest::prelude::*;

use super::*;

fn bytes(hex: &str) -> Vec<u8> {
    let digits: Vec<u8> = hex
        .chars()
        .filter_map(|digit| u8::try_from(digit.to_digit(16)?).ok())
        .collect();
    let pairs = digits.chunks(2);
    pairs.map(|pair| pair[0] << 4 | pair[1]).collect()
}

fn some_of<const N: usize>(hex: &str) -> [u8; N] {
    bytes(hex).try_into().unwrap()
}

/// Of the examples for the making of keys (RFC 3711, B.3).
fn keys() -> Keys {
    Keys {
        key: some_of("e1f97a0d3e018be0d64fa32c06de4139"),
        salt: some_of("0ec675ad498afeebb6960b3aabe6"),
    }
}

fn both() -> (Sealer, Opener) {
    (Sealer::new(&keys()), Opener::new(&keys()))
}

fn packet(number: u16, source: u32, body: &[u8]) -> Vec<u8> {
    let mut packet = vec![0x80, 0];
    packet.extend(number.to_be_bytes());
    packet.extend([1, 2, 3, 4]);
    packet.extend(source.to_be_bytes());
    packet.extend(body);
    packet
}

fn report(source: u32, body: &[u8]) -> Vec<u8> {
    let mut packet = vec![0x80, 201, 0, 1];
    packet.extend(source.to_be_bytes());
    packet.extend(body);
    packet
}

/// What is in it, if it is good.
fn open(opener: &mut Opener, sealed: &[u8]) -> Option<Vec<u8>> {
    let mut sealed = sealed.to_vec();
    let length = opener.sound(&mut sealed)?;
    sealed.truncate(length);
    Some(sealed)
}

fn open_report(opener: &mut Opener, sealed: &[u8]) -> Option<Vec<u8>> {
    let mut sealed = sealed.to_vec();
    let length = opener.report(&mut sealed)?;
    sealed.truncate(length);
    Some(sealed)
}

#[test]
fn the_keys_are_those_of_the_rfc() {
    let session = Session::new(&keys(), For::Sound);
    assert_eq!(session.key, some_of("c61e7a93744f39ee10734afe3ff7a087"));
    assert_eq!(session.salt, some_of("30cbbc08863d8c85d49db34a9ae1"));
    let sign = "cebe321f6ff7716b6fd4ab49af256a156d38baa4";
    let same = <Hmac<Sha1> as KeyInit>::new_from_slice(&bytes(sign)).unwrap();
    let whole = |mut mac: Hmac<Sha1>| {
        mac.update(b"anything");
        mac.finalize().into_bytes()
    };
    assert_eq!(whole(session.signs), whole(same));
}

/// RFC 3711, B.2.
#[test]
fn the_stream_is_that_of_the_rfc() {
    let session = Session {
        key: some_of("2b7e151628aed2a6abf7158809cf4f3c"),
        salt: some_of("f0f1f2f3f4f5f6f7f8f9fafbfcfd"),
        signs: <Hmac<Sha1> as KeyInit>::new_from_slice(&[]).unwrap(),
    };
    let mut stream = [0; 48];
    session.crypt(0, 0, &mut stream);
    let known = "e03ead0935c95e80e166b16dd92b4eb4
                 d23513162b02d0f72a43a2fe4a5f97ab
                 41e95b3bb0a2e8dd477901e4fca894c0";
    assert_eq!(stream.to_vec(), bytes(known));
}

/// The packets by which others test the same.
#[test]
fn whole_packets_are_as_others_make_them() {
    let (mut sealer, mut opener) = both();
    let body = [0xab; 16];
    let mut sound = bytes("800f1234decafbadcafebabe");
    sound.extend(body);
    let sealed = bytes(
        "800f1234decafbadcafebabe4e55dc4ce79978d88ca4d215949d2402
         b78d6acc99ea179b8dbb",
    );
    assert_eq!(sealer.sound(sound.clone()), Some(sealed.clone()));
    assert_eq!(open(&mut opener, &sealed), Some(sound));

    let mut report = bytes("81c8000bcafebabe");
    report.extend(body);
    let sealed = bytes(
        "81c8000bcafebabe7128035be487b9bdbef89041f977a5a8
         80000001993e08cd54d6c1230798",
    );
    // Theirs is the second one.
    sealer.next = 1;
    assert_eq!(sealer.report(report.clone()), Some(sealed.clone()));
    assert_eq!(open_report(&mut opener, &sealed), Some(report));
}

#[test]
fn a_changed_bit_is_seen_and_leaves_no_trace() {
    let (mut sealer, mut opener) = both();
    let clear = packet(7, 1, &[5; 20]);
    let sealed = sealer.sound(clear.clone()).unwrap();
    let clear_report = report(1, &[5; 20]);
    let sealed_report = sealer.report(clear_report.clone()).unwrap();
    for at in 0..sealed.len() {
        let mut other = sealed.clone();
        other[at] ^= 1;
        assert_eq!(open(&mut opener, &other), None, "{at}");
    }
    for at in 0..sealed_report.len() {
        let mut other = sealed_report.clone();
        other[at] ^= 1;
        assert_eq!(open_report(&mut opener, &other), None, "{at}");
    }
    assert!(opener.heard.0.is_empty() && opener.heard_reports.0.is_empty());
    assert_eq!(open(&mut opener, &sealed), Some(clear));
    let opened = open_report(&mut opener, &sealed_report);
    assert_eq!(opened, Some(clear_report));
}

#[test]
fn nothing_counts_twice() {
    let (mut sealer, mut opener) = both();
    let sealed: Vec<_> = (0..200)
        .map(|number| sealer.sound(packet(number, 1, b"hello")).unwrap())
        .collect();
    for at in [0, 1, 3, 2, 150, 100, 23] {
        assert!(open(&mut opener, &sealed[at]).is_some(), "{at}");
        assert!(open(&mut opener, &sealed[at]).is_none(), "{at} again");
    }
    // Too old to be sure.
    assert!(open(&mut opener, &sealed[22]).is_none());

    let sealed: Vec<_> = (0..3)
        .map(|_| sealer.report(report(1, b"hello")).unwrap())
        .collect();
    for at in [1, 0, 2] {
        assert!(open_report(&mut opener, &sealed[at]).is_some(), "{at}");
        assert!(open_report(&mut opener, &sealed[at]).is_none(), "{at}");
    }
}

/// Two packets with one number would be two with one stream.
#[test]
fn no_number_goes_out_twice() {
    let (mut sealer, _) = both();
    assert!(sealer.sound(packet(5, 1, b"one")).is_some());
    assert!(sealer.sound(packet(5, 1, b"two")).is_none());
    assert!(sealer.sound(packet(5, 2, b"two")).is_some());
    // One that is late is as good as any other.
    assert!(sealer.sound(packet(4, 1, b"two")).is_some());
    assert!(sealer.sound(packet(4, 1, b"two")).is_none());

    // Nor by a source that comes back after it has been forgotten.
    for source in 3..=4 {
        assert!(sealer.sound(packet(5, source, b"one")).is_some());
    }
    assert!(sealer.sound(packet(5, 5, b"one")).is_none());
    assert!(sealer.sound(packet(6, 1, b"one")).is_some());

    sealer.next = IS_ENCRYPTED - 1;
    assert!(sealer.report(report(1, b"last")).is_some());
    assert!(sealer.report(report(1, b"one more")).is_none());
    assert!(sealer.report(report(1, b"one more")).is_none());
}

/// After 65,535 comes 0, and the count goes on.
#[test]
fn the_numbers_begin_again() {
    let (mut sealer, mut opener) = both();
    let numbers = [65_534, 65_535, 0, 1, 65_533, 2];
    let mut all = Vec::new();
    for number in numbers {
        let clear = packet(number, 1, b"hello");
        let sealed = sealer.sound(clear.clone()).unwrap();
        assert_eq!(open(&mut opener, &sealed), Some(clear), "{number}");
        all.push(sealed);
    }
    let indexes = [65_534, 65_535, 65_536, 65_537, 65_533, 65_538];
    assert_eq!(indexes.map(round), [0, 0, 1, 1, 0, 1].map(u32::to_be_bytes));
    assert_eq!(opener.heard.0[0].1.newest, 65_538);
    for sealed in all {
        assert_eq!(open(&mut opener, &sealed), None);
    }
}

#[test]
fn a_late_one_from_before_the_beginning_is_none() {
    let window = Window::new(3);
    assert_eq!(window.index(65_535), None);
    assert_eq!(window.index(4), Some(4));
    let (mut sealer, _) = both();
    assert!(sealer.sound(packet(3, 1, b"first")).is_some());
    assert!(sealer.sound(packet(65_535, 1, b"before")).is_none());
}

#[test]
fn only_so_many_sources_are_kept() {
    let (_, mut opener) = both();
    for source in 1..=9 {
        // Each of them has a sealer of its own, or it would run out of room as well.
        let mut sealer = Sealer::new(&keys());
        let sealed = sealer.sound(packet(1, source, b"hello")).unwrap();
        assert!(open(&mut opener, &sealed).is_some());
        assert!(opener.heard.0.len() <= SOURCES);
    }
}

#[test]
fn more_in_front_of_the_sound_stays_readable() {
    let (mut sealer, mut opener) = both();
    // One other source, and an extension of one word.
    let mut clear = packet(1, 1, &[]);
    clear[0] = 0x91;
    let more = [0, 0, 0, 9, 0xbe, 0xde, 0, 1, 1, 2, 3, 4];
    clear.extend(more);
    clear.extend(b"hello");
    let sealed = sealer.sound(clear.clone()).unwrap();
    assert_eq!(sealed[..24], clear[..24]);
    assert_ne!(sealed[24..29], clear[24..29]);
    assert_eq!(open(&mut opener, &sealed), Some(clear.clone()));

    // One that says it has more in front than there is.
    clear.truncate(20);
    assert_eq!(sealer.sound(clear), None);
}

#[test]
fn a_report_in_the_clear_is_refused() {
    let (_, mut opener) = both();
    let mut packet = report(1, b"hello");
    packet.extend(5_u32.to_be_bytes());
    let tag = opener.reports.sign(&packet, &[]);
    packet.extend(tag);
    assert_eq!(open_report(&mut opener, &packet), None);
    assert!(opener.heard_reports.0.is_empty());
}

#[test]
fn keys_are_not_written_down() {
    assert_eq!(format!("{:?}", keys()), "(hidden)");
}

proptest! {
    #[test]
    fn whatever_is_sealed_can_be_opened(
        start: u16,
        steps in proptest::collection::vec((0..40_u16, 0..60_usize), 1..60),
    ) {
        let (mut sealer, mut opener) = both();
        let mut number = start;
        for (step, length) in steps {
            number = number.wrapping_add(step + 1);
            let clear = packet(number, 1, &vec![9; length]);
            let sealed = sealer.sound(clear.clone()).unwrap();
            prop_assert_eq!(sealed.len(), clear.len() + TAG);
            prop_assert_eq!(open(&mut opener, &sealed), Some(clear));
        }
    }

    #[test]
    fn nothing_breaks_it(
        mut packet in proptest::collection::vec(any::<u8>(), 0..80),
        is_right: bool,
    ) {
        if let Some(first) = packet.first_mut().filter(|_| is_right) {
            *first = *first & 0x3f | 0x80;
        }
        let (mut sealer, mut opener) = both();
        prop_assert_eq!(open(&mut opener, &packet), None);
        prop_assert_eq!(open_report(&mut opener, &packet), None);
        if let Some(sealed) = sealer.sound(packet.clone()) {
            prop_assert_eq!(open(&mut opener, &sealed), Some(packet.clone()));
        }
        if let Some(sealed) = sealer.report(packet.clone()) {
            let is_one = packet[0] >> 6 == 2;
            let opened = open_report(&mut opener, &sealed);
            prop_assert_eq!(opened, is_one.then_some(packet));
        }
    }

    /// The window against a list of everything that has come.
    #[test]
    fn the_window_knows_what_has_come(
        steps in proptest::collection::vec(-140..140_i64, 1..100),
    ) {
        let first = 100_000;
        let mut window = Window::new(first);
        let mut seen = std::collections::BTreeSet::from([first]);
        let mut newest = first;
        for step in steps {
            let index = newest.saturating_add_signed(step);
            let number = low(index);
            prop_assert_eq!(window.index(number), Some(index));
            let is_old = index + 128 <= newest;
            prop_assert_eq!(window.has(index), is_old || seen.contains(&index));
            window.put(index);
            if !is_old {
                seen.insert(index);
            }
            newest = newest.max(index);
            prop_assert_eq!(window.newest, newest);
        }
    }
}
