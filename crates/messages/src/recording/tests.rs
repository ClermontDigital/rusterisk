use super::*;

/// The sound of 20 ms, each packet another one.
fn packet(n: u8) -> Vec<u8> {
    vec![n; 160]
}

fn samples(bytes: &[u8]) -> Vec<i16> {
    let samples = bytes.chunks_exact(2);
    samples
        .map(|it| i16::from_le_bytes([it[0], it[1]]))
        .collect()
}

/// The first sample of each packet.
fn firsts(bytes: &[u8]) -> Vec<i16> {
    samples(bytes).into_iter().step_by(160).collect()
}

#[test]
fn a_law_is_read_as_the_standard_says() {
    // The quietest and the loudest ones, and one in the middle of each kind.
    for (byte, sample) in [
        (0xd5, 8),
        (0x55, -8),
        (0xaa, 32_256),
        (0x2a, -32_256),
        (0xc5, 264),
        (0x45, -264),
        (0xf5, 528),
        (0x80, 5_504),
    ] {
        assert_eq!(linear(byte), sample, "{byte:#x}");
    }
    // Every step is louder than the one before.
    let steps = (0..=127_u8).map(|step| linear((step | 0x80) ^ 0x55));
    assert!(steps.collect::<Vec<_>>().is_sorted_by(|a, b| a < b));
}

/// What has been given away is still a part of it.
#[test]
fn what_is_written_down_still_counts() {
    let mut recording = Recording::default();
    recording.add(0, &[0x55; 8_000]);
    let whole = (recording.length(), recording.bytes());
    assert_eq!(whole.0, Duration::from_secs(1));
    // Half a second of it waits for packets that are late.
    assert_eq!(recording.ready().len(), 8_000);
    assert_eq!((recording.length(), recording.bytes()), whole);
    assert_eq!(recording.rest().len(), 8_000);
    assert_eq!((recording.length(), recording.bytes()), whole);
}

#[test]
fn packets_come_in_any_order() {
    let mut recording = Recording::default();
    for n in [1, 0, 3, 2, 2, 5] {
        recording.add(u32::from(n) * 160, &packet(n));
    }
    assert_eq!(recording.length(), Duration::from_millis(120));
    let expected: Vec<_> = [0, 1, 2, 3]
        .map(linear)
        .into_iter()
        .chain([0, linear(5)])
        .collect();
    assert_eq!(firsts(&recording.rest()), expected);
    assert_eq!(recording.rest(), [0; 0]);
}

#[test]
fn a_late_packet_has_its_place_for_half_a_second() {
    let mut recording = Recording::default();
    let mut bytes = Vec::new();
    for n in 1..=25 {
        recording.add(n * 160, &packet(1));
        bytes.extend(recording.ready());
    }
    // The place of the first one is still open.
    assert_eq!(samples(&bytes).len(), 160);
    recording.add(0, &packet(9));
    recording.add(160, &packet(7));
    bytes.extend(recording.rest());
    let firsts = firsts(&bytes);
    assert_eq!(firsts.len(), 26);
    assert_eq!(firsts[..3], [0, linear(7), linear(1)]);
}

/// Whoever calls can say that a packet belongs anywhere.
#[test]
fn it_is_never_longer_than_a_message_may_be() {
    let mut recording = Recording::default();
    for at in [u32::MAX, u32::MAX - 100, longest(), longest() - 10, 0] {
        recording.add(at, &packet(1));
    }
    assert_eq!(recording.length(), LONGEST_MESSAGE);
    assert_eq!(recording.bytes(), Recording::most_bytes());
    let all = recording.ready().len() + recording.rest().len();
    assert_eq!(all as u64 + HEADER as u64, Recording::most_bytes());
    recording.add(0, &packet(1));
    assert_eq!(recording.rest(), [0; 0]);
}

#[test]
fn the_header_says_what_follows() {
    let header = header(1_000);
    let number = |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().unwrap());
    let word = |at: usize| u16::from_le_bytes(header[at..at + 2].try_into().unwrap());
    assert_eq!(&header[..4], b"RIFF");
    assert_eq!(number(4), 1_036);
    assert_eq!(&header[8..16], b"WAVEfmt ");
    assert_eq!((number(16), word(20), word(22)), (16, 1, 1));
    assert_eq!((number(24), number(28)), (8_000, 16_000));
    assert_eq!((word(32), word(34)), (2, 16));
    assert_eq!(&header[36..40], b"data");
    assert_eq!(number(40), 1_000);
}
