use proptest::prelude::*;

use super::*;

const PASSWORD: &str = "VOkJxbRl1RmTxUk/WvJxBt";

fn bytes(hex: &str) -> Vec<u8> {
    let digits: Vec<u8> = hex
        .chars()
        .filter_map(|digit| u8::try_from(digit.to_digit(16)?).ok())
        .collect();
    let pairs = digits.chunks(2);
    pairs.map(|pair| pair[0] << 4 | pair[1]).collect()
}

/// The examples of RFC 5769.
fn question() -> Vec<u8> {
    bytes(
        "00010058 2112a442 b7e7a701bc34d686fa87dfae
         80220010 5354554e207465737420636c69656e74
         00240004 6e0001ff
         80290008 932ff9b151263b36
         00060009 6576746a3a68367659202020
         00080014 9aeaa70cbfd8cb56781ef2b5b2d3f249c1b571a2
         80280004 e57a3bcf",
    )
}

fn answers() -> [(Vec<u8>, SocketAddr); 2] {
    let four = "0101003c 2112a442 b7e7a701bc34d686fa87dfae
         8022000b 7465737420766563746f7220
         00200008 0001a147e112a643
         00080014 2b91f599fd9e90c38c7489f92af9ba53f06be7d7
         80280004 c07d4c96";
    let six = "01010048 2112a442 b7e7a701bc34d686fa87dfae
         8022000b 7465737420766563746f7220
         00200014 0002a1470113a9faa5d3f179bc25f4b5bed2b9d9
         00080014 a382954e4be67bf11784c97c8292c275bfe3ed41
         80280004 c8fb0b4c";
    [
        (bytes(four), "192.0.2.1:32853".parse().unwrap()),
        (
            bytes(six),
            "[2001:db8:1234:5678:11:2233:4455:6677]:32853"
                .parse()
                .unwrap(),
        ),
    ]
}

#[test]
fn the_question_in_the_rfc_is_read() {
    let packet = question();
    assert!(is_stun(&packet));
    let message = Message::read(&packet).unwrap();
    assert_eq!(message.id[..3], [0xb7, 0xe7, 0xa7]);
    let kind = Kind::Question {
        names: ("evtj", "h6vY"),
        nominates: false,
    };
    assert_eq!(message.kind, kind);
    assert!(message.is_signed(PASSWORD));
    assert!(!message.is_signed("VOkJxbRl1RmTxUk/WvJxBu"));
}

#[test]
fn the_answers_in_the_rfc_are_read() {
    for (packet, from) in answers() {
        let message = Message::read(&packet).unwrap();
        assert_eq!(message.kind, Kind::Answer);
        assert!(message.is_signed(PASSWORD));
        assert_eq!(seen_at(&packet), Some(from));
    }
}

#[test]
fn our_answer_says_what_the_one_in_the_rfc_does() {
    for (packet, from) in answers() {
        let id = Message::read(&packet).unwrap().id;
        let ours = answer(id, from, PASSWORD);
        let message = Message::read(&ours).unwrap();
        assert_eq!((message.kind, message.id), (Kind::Answer, id));
        assert!(message.is_signed(PASSWORD));
        assert_eq!(seen_at(&ours), Some(from));
        // Bit for bit, but for the name of the program.
        let theirs = &packet[HEADER + 16..packet.len() - 32];
        assert_eq!(&ours[HEADER..ours.len() - 32], theirs);
    }
    // One that a socket for both kinds of addresses gives.
    let ours = answer([7; 12], "[::ffff:192.0.2.1]:9".parse().unwrap(), PASSWORD);
    assert_eq!(seen_at(&ours), Some("192.0.2.1:9".parse().unwrap()));
}

#[test]
fn our_question_is_one() {
    let packet = ask([7; 12], ("them", "ours"), PASSWORD);
    let message = Message::read(&packet).unwrap();
    let kind = Kind::Question {
        names: ("them", "ours"),
        nominates: false,
    };
    assert_eq!((message.kind, message.id), (kind, [7; 12]));
    assert!(message.is_signed(PASSWORD));
    // It has to say how good the way is, or a browser refuses it.
    assert!(packet.windows(4).any(|part| part == [0, 0x24, 0, 4]));
    assert!(packet.windows(4).any(|part| part == [0x80, 0x29, 0, 8]));
}

/// With these attributes between the name and the signature.
fn with(more: &[(u16, &[u8])]) -> Vec<u8> {
    let mut packet = begin(QUESTION, [7; 12]);
    add(&mut packet, USER, b"ours:them");
    for (what, value) in more {
        add(&mut packet, *what, value);
    }
    end(packet, PASSWORD)
}

#[test]
fn a_browser_nominates_a_way() {
    // What Chrome sends beside that: the kind of network, that it decides, and its first words of
    // the handshake.
    let packet = with(&[
        (0xc057, &[0, 1, 0, 10]),
        (0x802a, &[9; 8]),
        (0xc070, &[1; 33]),
        (NOMINATES, &[]),
        (PRIORITY, &[1; 4]),
    ]);
    let Some(Message {
        kind: Kind::Question { names, nominates },
        ..
    }) = Message::read(&packet)
    else {
        panic!("not read");
    };
    assert_eq!((names, nominates), (("ours", "them"), true));
}

#[test]
fn whatever_has_to_be_known_and_is_not_makes_it_none() {
    assert!(Message::read(&with(&[(0x7fff, &[1])])).is_none());
    assert!(Message::read(&with(&[(0x8000, &[1])])).is_some());
}

#[test]
fn what_stands_behind_the_signature_does_not_count() {
    let mut packet = with(&[]);
    packet.truncate(packet.len() - 8);
    add(&mut packet, NOMINATES, &[]);
    let whole = length(packet.len() + 8);
    packet[2..4].copy_from_slice(&whole);
    let sum = checksum(&packet).to_be_bytes();
    add(&mut packet, FINGERPRINT, &sum);
    let message = Message::read(&packet).unwrap();
    assert!(message.is_signed(PASSWORD));
    let kind = Kind::Question {
        names: ("ours", "them"),
        nominates: false,
    };
    assert_eq!(message.kind, kind);
}

#[test]
fn without_a_name_a_signature_or_a_checksum_it_is_none() {
    let mut nameless = begin(QUESTION, [7; 12]);
    add(&mut nameless, NOMINATES, &[]);
    assert!(Message::read(&end(nameless, PASSWORD)).is_none());
    let mut one = begin(QUESTION, [7; 12]);
    add(&mut one, USER, b"ours");
    assert!(Message::read(&end(one, PASSWORD)).is_none());

    let good = with(&[]);
    for cut in [8, 32] {
        let mut packet = good.clone();
        packet.truncate(packet.len() - cut);
        let whole = length(packet.len());
        packet[2..4].copy_from_slice(&whole);
        assert!(Message::read(&packet).is_none(), "{cut}");
    }
}

#[test]
fn a_changed_bit_is_seen() {
    let good = with(&[(NOMINATES, &[])]);
    for at in 0..good.len() {
        for bit in 0..8 {
            let mut packet = good.clone();
            packet[at] ^= 1 << bit;
            let is_good = Message::read(&packet).is_some();
            assert!(!is_good, "{at}, {bit}");
        }
    }
}

proptest! {
    #[test]
    fn nothing_breaks_it(
        mut packet in proptest::collection::vec(any::<u8>(), 0..200),
        kind in 0..3_u8,
        fits: bool,
    ) {
        if let Some(front) = packet.first_chunk_mut::<8>() {
            front[..2].copy_from_slice(&[kind & 1, 1]);
            front[4..].copy_from_slice(&COOKIE);
        }
        if fits && packet.len() >= HEADER {
            let whole = length(packet.len());
            packet[2..4].copy_from_slice(&whole);
        }
        prop_assert!(Message::read(&packet).is_none());
        let _ = seen_at(&packet);
    }

    #[test]
    fn a_cut_one_is_none(short in 0..80_usize) {
        let good = question();
        let end = good.len().saturating_sub(1 + short);
        prop_assert!(Message::read(&good[..end]).is_none());
    }
}
