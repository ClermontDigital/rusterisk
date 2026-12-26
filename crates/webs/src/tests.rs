use proptest::prelude::*;

use super::*;

const MASK: [u8; 4] = [0x37, 0xfa, 0x21, 0x3d];
const LONGEST: usize = 70_000;

/// All that comes of these bytes.
fn read(bytes: &[u8]) -> Result<Vec<Got>, Wrong> {
    read_in(&mut Incoming::new(LONGEST), bytes)
}

fn read_in(incoming: &mut Incoming, mut bytes: &[u8]) -> Result<Vec<Got>, Wrong> {
    let mut all = Vec::new();
    while let Some(got) = incoming.next(&mut bytes)? {
        all.push(got);
    }
    assert!(bytes.is_empty());
    Ok(all)
}

fn says(text: &str) -> Got {
    Got::Message(text.into())
}

/// RFC 6455, 5.7.
#[test]
fn the_examples_of_the_rfc() {
    let hello = [
        0x81, 0x85, 0x37, 0xfa, 0x21, 0x3d, 0x7f, 0x9f, 0x4d, 0x51, 0x58,
    ];
    assert_eq!(read(&hello), Ok(vec![says("Hello")]));
    assert_eq!(browser::message("Hello", MASK), hello);
    let pong = [
        0x8a, 0x85, 0x37, 0xfa, 0x21, 0x3d, 0x7f, 0x9f, 0x4d, 0x51, 0x58,
    ];
    assert_eq!(read(&pong), Ok(vec![Got::Pong(b"Hello".into())]));

    assert_eq!(message("Hello"), [0x81, 5, b'H', b'e', b'l', b'l', b'o']);
    assert_eq!(ping(b"Hello"), [0x89, 5, b'H', b'e', b'l', b'l', b'o']);
    assert_eq!(bytes(&[0xff; 256])[..4], [0x82, 0x7e, 1, 0]);
    let long = bytes(&[0xff; 65_536]);
    assert_eq!(long[..10], [0x82, 0x7f, 0, 0, 0, 0, 0, 1, 0, 0]);
    assert_eq!(close(1000), [0x88, 2, 3, 0xe8]);
}

/// What says something about the connection can come in the middle.
#[test]
fn a_message_in_parts() {
    let [first, second, last] = &browser::in_parts(&[b"Hel", b"", b"lo"], MASK)[..] else {
        panic!("three parts");
    };
    let mut incoming = Incoming::new(LONGEST);
    assert_eq!(read_in(&mut incoming, first), Ok(vec![]));
    let ping = browser::ping(b"there?", MASK);
    let all = [&ping[..], second, &ping, last].concat();
    let there = || Got::Ping(b"there?".into());
    let expected = vec![there(), there(), says("Hello")];
    assert!(!incoming.is_between_messages());
    assert_eq!(read_in(&mut incoming, &all), Ok(expected));
    assert!(incoming.is_between_messages());
}

#[test]
fn every_length_has_its_header() {
    for length in [0, 1, 125, 126, 127, 65_535, 65_536, LONGEST] {
        let text = "x".repeat(length);
        assert_eq!(read(&browser::message(&text, MASK)), Ok(vec![says(&text)]));
        let ours = message(&text);
        assert_eq!(browser::read(&ours), Some((says(&text), &[][..])));
    }
}

/// Whoever says how long it is, is believed. So nothing of it is kept.
#[test]
fn a_message_that_is_too_long() {
    let too_long = browser::message(&"x".repeat(LONGEST + 1), MASK);
    // The header is enough.
    assert_eq!(read(&too_long[..10]), Err(Wrong::TooLong));
    let most = [0x81, 0xff, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];
    assert_eq!(read(&most), Err(Wrong::TooLong));
    // Together they are too long.
    let half = "x".repeat(LONGEST / 2 + 1);
    let parts = browser::in_parts(&[half.as_bytes(), half.as_bytes()], MASK).concat();
    assert_eq!(read(&parts), Err(Wrong::TooLong));
    // What is said about the connection does not count.
    let mut incoming = Incoming::new(3);
    let [first, last] = &browser::in_parts(&[b"ab", b"c"], MASK)[..] else {
        panic!("two parts");
    };
    let between = browser::ping(b"four", MASK);
    let all = [first, &between, last].map(|it| &it[..]);
    assert_eq!(read_in(&mut incoming, &all.concat()).unwrap().len(), 2);
}

#[test]
fn what_nobody_may_send() {
    let whole = browser::message("Hello", MASK);
    let changed = |at: usize, byte: u8| {
        let mut frame = whole.clone();
        frame[at] = byte;
        frame
    };
    let more = browser::in_parts(&[b"a", b"b"], MASK);
    let long_ping = [&[0x89, 0xfe, 0, 126][..], &MASK, &[0; 126]].concat();
    for (what, bytes) in [
        ("a bit that means nothing", changed(0, 0xc1)),
        ("a kind that nobody knows", changed(0, 0x83)),
        ("no mask", message("Hello")),
        ("the rest of nothing", more[1].clone()),
        ("two that begin", [&more[0][..], &more[0]].concat()),
        ("a ping in parts", changed(0, 0x09)),
        ("a long ping", long_ping),
        ("a length in two bytes", vec![0x81, 0xfe, 0, 125]),
        ("in eight", vec![0x81, 0xff, 0, 0, 0, 0, 0, 0, 0xff, 0xff]),
        ("below zero", vec![0x81, 0xff, 0x80, 0, 0, 0, 0, 0, 0, 0]),
        ("half a reason", [&[0x88, 0x81][..], &MASK, &[0]].concat()),
        ("a reason that is none", browser::close(1005, "", MASK)),
        ("another one", browser::close(999, "", MASK)),
    ] {
        assert_eq!(read(&bytes), Err(Wrong::AgainstTheRules), "{what}");
    }
}

#[test]
fn text_has_to_be_text() {
    let parts = browser::in_parts(&[&[0xc3], &[0xa4]], MASK).concat();
    assert_eq!(read(&parts), Ok(vec![says("ä")]));
    let half = browser::in_parts(&[&[0xc3], b"a"], MASK).concat();
    assert_eq!(read(&half), Err(Wrong::NoText));
    // As bytes it can be anything.
    let sent = browser::bytes(&[0xc3], MASK);
    assert_eq!(read(&sent), Ok(vec![Got::Message(vec![0xc3])]));
    assert_eq!(bytes(&[0xc3])[0], 0x82);
    assert_eq!(bytes("ä".as_bytes())[0], 0x81);
}

#[test]
fn how_a_connection_ends() {
    let sent = browser::close(4000, "the page goes", MASK);
    assert_eq!(read(&sent), Ok(vec![Got::Close(Some(4000))]));
    let silent = [&[0x88, 0x80][..], &MASK].concat();
    assert_eq!(read(&silent), Ok(vec![Got::Close(None)]));
    assert_eq!(browser::read(&close(4001)), {
        Some((Got::Close(Some(4001)), &[][..]))
    });
    for (wrong, code) in [
        (Wrong::AgainstTheRules, 1002),
        (Wrong::NoText, 1007),
        (Wrong::TooLong, 1009),
    ] {
        assert_eq!(wrong.code(), code);
    }
}

#[test]
fn a_long_ping_of_ours_is_cut() {
    assert_eq!(ping(&[7; 200]).len(), 127);
}

fn frame() -> impl Strategy<Value = Vec<u8>> {
    let content = prop::collection::vec(any::<u8>(), 0..300);
    prop_oneof![
        3 => "[ -~]{0,300}".prop_map(|text| browser::message(&text, MASK)),
        1 => content.clone().prop_map(|content| browser::bytes(&content, MASK)),
        2 => prop::collection::vec("[ -~]{0,50}", 1..5).prop_map(|parts| {
            let parts: Vec<_> = parts.iter().map(String::as_bytes).collect();
            browser::in_parts(&parts, MASK).concat()
        }),
        1 => "[ -~]{0,125}".prop_map(|text| browser::ping(text.as_bytes(), MASK)),
        1 => content,
    ]
}

proptest! {
    /// It does not matter how the bytes are cut on their way.
    #[test]
    fn pieces_make_no_difference(
        frames in prop::collection::vec(frame(), 0..8),
        cuts in prop::collection::vec(1..40_usize, 1..20),
    ) {
        let bytes = frames.concat();
        let whole = read_until_wrong(&mut Incoming::new(400), [&bytes[..]]);
        let mut pieces = Vec::new();
        let mut rest = &bytes[..];
        for cut in cuts.iter().cycle() {
            if rest.is_empty() {
                break;
            }
            let (piece, others) = rest.split_at(rest.len().min(*cut));
            pieces.push(piece);
            rest = others;
        }
        let cut = read_until_wrong(&mut Incoming::new(400), pieces);
        prop_assert_eq!(whole, cut);
    }

    #[test]
    fn nothing_is_longer_than_it_may_be(
        bytes in prop::collection::vec(any::<u8>(), 0..2000),
        longest in 0..100_usize,
    ) {
        let (all, _) = read_until_wrong(&mut Incoming::new(longest), [&bytes[..]]);
        for got in all {
            if let Got::Message(message) = got {
                prop_assert!(message.len() <= longest);
            }
        }
    }
}

fn read_until_wrong<'a>(
    incoming: &mut Incoming,
    pieces: impl IntoIterator<Item = &'a [u8]>,
) -> (Vec<Got>, Option<Wrong>) {
    let mut all = Vec::new();
    for mut piece in pieces {
        loop {
            match incoming.next(&mut piece) {
                Ok(Some(got)) => {
                    let is_over = matches!(got, Got::Close(_));
                    all.push(got);
                    if is_over {
                        return (all, None);
                    }
                }
                Ok(None) => break,
                Err(wrong) => return (all, Some(wrong)),
            }
        }
        let kept = incoming.message.capacity() + incoming.control.capacity();
        assert!(
            kept <= 2 * incoming.longest + 4 * CONTROL,
            "it keeps {kept}"
        );
    }
    (all, None)
}
