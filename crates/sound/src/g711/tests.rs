use super::*;

/// The step of this byte, from the quietest one, as the tables of G.711 count them.
fn step(codec: Codec, byte: u8) -> u8 {
    match codec {
        Codec::Pcma => ((byte ^ 0x55) & 0x7f) + 1,
        _ => (byte ^ 0x7f) & 0x7f,
    }
}

/// How loud it is, from Tables 1 and 2. The loudest sound is 3.14 dB above the test tone in A-law
/// and 3.17 dB in µ-law, so the numbers of the two are not of the same size. The exponents are these
/// two through 20.
fn loudness(codec: Codec, byte: u8) -> f64 {
    let (segment, step) = match codec {
        Codec::Pcma => ((byte ^ 0x55) >> 4 & 7, (byte ^ 0x55) & 15),
        _ => (!byte >> 4 & 7, !byte & 15),
    };
    let middle = 2 * u32::from(step);
    match codec {
        Codec::Pcma => {
            let size = match segment {
                0 => middle + 1,
                _ => (middle + 33) << (segment - 1),
            };
            f64::from(size) / 4096.0 * 10_f64.powf(0.157)
        }
        _ => f64::from(((middle + 33) << segment) - 33) / 8159.0 * 10_f64.powf(0.1585),
    }
}

fn convert(from: Codec, to: Codec, byte: u8) -> u8 {
    let mut sound = [byte];
    Converter::new(from, to).unwrap().convert(&mut sound);
    sound[0]
}

const BOTH: [(Codec, Codec); 2] = [(Codec::Pcma, Codec::Pcmu), (Codec::Pcmu, Codec::Pcma)];

/// The standard names the two steps for which that is not so. With them, a call that is converted
/// there and back keeps the first seven bits.
#[test]
fn each_byte_becomes_the_one_that_is_nearest() {
    for (from, to) in BOTH {
        for byte in 0..=u8::MAX {
            let loud = loudness(from, byte);
            let distance = |other: &u8| (loudness(to, *other) - loud).abs();
            let same_side = (0..=u8::MAX).filter(|other| (other ^ byte) & 0x80 == 0);
            let nearest = same_side.min_by(|a, b| distance(a).total_cmp(&distance(b)));
            let expected = match (from, step(from, byte)) {
                (Codec::Pcma, 80) => 79,
                (Codec::Pcmu, 80) => 81,
                _ => step(to, nearest.unwrap()),
            };
            let other = convert(from, to, byte);
            assert_eq!(step(to, other), expected, "{from:?} {byte}");
            assert_eq!((other ^ byte) & 0x80, 0, "{from:?} {byte}");
        }
    }
}

/// Note 2 of Tables 3 and 4 says for which steps.
#[test]
fn there_and_back_a_byte_differs_by_one_step_at_most() {
    let changed = BOTH.map(|(from, to)| {
        let mut changed = Vec::new();
        for byte in 0..=u8::MAX {
            let back = convert(to, from, convert(from, to, byte));
            assert!(back == byte || back == byte ^ 1, "{from:?} {byte}");
            assert!(step(from, back).abs_diff(step(from, byte)) <= 1);
            if back != byte && byte & 0x80 != 0 {
                changed.push(step(from, byte));
            }
        }
        changed.sort_unstable();
        changed
    });
    let a_law = vec![26, 28, 30, 32, 45, 47, 63, 80];
    let u_law = vec![0, 2, 4, 6, 8, 10, 12, 14];
    assert_eq!(changed, [a_law, u_law]);
}

/// The tone in Tables 5 and 6, with which each device can be compared.
#[test]
fn the_test_tone_is_the_same_in_both() {
    let a_law = [0x34, 0x21, 0x21, 0x34, 0xb4, 0xa1, 0xa1, 0xb4];
    let u_law = [0x1e, 0x0b, 0x0b, 0x1e, 0x9e, 0x8b, 0x8b, 0x9e];
    let convert = |from, to, mut sound: [u8; 8]| {
        Converter::new(from, to).unwrap().convert(&mut sound);
        sound
    };
    assert_eq!(convert(Codec::Pcma, Codec::Pcmu, a_law), u_law);
    assert_eq!(convert(Codec::Pcmu, Codec::Pcma, u_law), a_law);
    for codec in [Codec::Pcma, Codec::Pcmu, Codec::Digits] {
        assert_eq!(convert(codec, codec, a_law), a_law);
    }
}

#[test]
fn a_digit_is_no_sound() {
    for codec in [Codec::Pcma, Codec::Pcmu] {
        assert!(Converter::new(Codec::Digits, codec).is_none());
        assert!(Converter::new(codec, Codec::Digits).is_none());
    }
}
