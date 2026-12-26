//! What `rustls` does not hand out of a certificate: from when to when it counts, and its public
//! key as it stands in it. Everything else about a certificate is decided by `rustls`.
//!
//! It reads the form that certificates must have (DER) and nothing wider: one way to write a
//! length, and nothing after the end.
//!
//! What it reads comes out of the files of this front, which the certificate program or a
//! person has written. No client sends a certificate, so no byte of a stranger gets here.

use crate::time::{Date, seconds};

const SEQUENCE: u8 = 0x30;
const INTEGER: u8 = 0x02;
/// The version, which is there for every certificate later than the first kind.
const VERSION: u8 = 0xa0;
/// A time with two digits for the year.
const UTC_TIME: u8 = 0x17;
/// A time with four.
const GENERALIZED_TIME: u8 = 0x18;

/// What is read out of a certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Read<'a> {
    /// The second since 1970 from which it counts.
    pub begins: u64,
    /// The one after which it does not count any more.
    pub ends: u64,
    /// Its public key with the kind of key, as the certificate has it.
    pub key: &'a [u8],
}

/// One piece.
struct Piece<'a> {
    tag: u8,
    content: &'a [u8],
    /// With its tag and its length.
    whole: &'a [u8],
    /// What follows it.
    rest: &'a [u8],
}

fn piece(input: &[u8]) -> Option<Piece<'_>> {
    let (&tag, after) = input.split_first()?;
    // A tag of several bytes is in nothing that is read here.
    if tag & 0x1f == 0x1f {
        return None;
    }
    let (&first, after) = after.split_first()?;
    let (length, after) = if first < 0x80 {
        (usize::from(first), after)
    } else {
        let digits = usize::from(first & 0x7f);
        // No length is a form for streams, and four digits are 4 GB.
        if digits == 0 || digits > 4 {
            return None;
        }
        let (digits, after) = after.split_at_checked(digits)?;
        if digits.first() == Some(&0) {
            return None;
        }
        let length = digits
            .iter()
            .fold(0_usize, |sum, digit| (sum << 8) | usize::from(*digit));
        // The short form has to be used where it is enough.
        if length < 0x80 {
            return None;
        }
        (length, after)
    };
    let (content, rest) = after.split_at_checked(length)?;
    let whole = input.get(..input.len() - rest.len())?;
    Some(Piece {
        tag,
        content,
        whole,
        rest,
    })
}

/// The next piece, which has to be of this kind.
fn next(input: &[u8], tag: u8) -> Option<Piece<'_>> {
    piece(input).filter(|piece| piece.tag == tag)
}

fn number(digits: &[u8]) -> Option<u64> {
    digits.iter().try_fold(0_u64, |sum, digit| {
        digit
            .is_ascii_digit()
            .then(|| sum * 10 + u64::from(digit - b'0'))
    })
}

/// A time as certificates write it: digits for the date and the time of day, and `Z` for UTC.
fn time(piece: &Piece<'_>) -> Option<u64> {
    let (year, rest) = match piece.tag {
        UTC_TIME => {
            let (year, rest) = piece.content.split_at_checked(2)?;
            let year = number(year)?;
            // RFC 5280, 4.1.2.5.1.
            (if year >= 50 { 1900 + year } else { 2000 + year }, rest)
        }
        GENERALIZED_TIME => {
            let (year, rest) = piece.content.split_at_checked(4)?;
            (number(year)?, rest)
        }
        _ => return None,
    };
    let &[m1, m2, d1, d2, h1, h2, n1, n2, s1, s2, b'Z'] = rest else {
        return None;
    };
    seconds(Date {
        year,
        month: number(&[m1, m2])?,
        day: number(&[d1, d2])?,
        hour: number(&[h1, h2])?,
        minute: number(&[n1, n2])?,
        second: number(&[s1, s2])?,
    })
}

/// Reads a certificate. `None` if it is not in its form, or ends before 1970 or after 9999.
pub fn certificate(der: &[u8]) -> Option<Read<'_>> {
    let all = next(der, SEQUENCE)?;
    if !all.rest.is_empty() {
        return None;
    }
    // What is signed. After it come the kind of signature and the signature.
    let signed = next(all.content, SEQUENCE)?;
    let first = piece(signed.content)?;
    let serial = if first.tag == VERSION {
        next(first.rest, INTEGER)?
    } else {
        first
    };
    if serial.tag != INTEGER {
        return None;
    }
    let signature = next(serial.rest, SEQUENCE)?;
    let issuer = next(signature.rest, SEQUENCE)?;
    let validity = next(issuer.rest, SEQUENCE)?;
    let subject = next(validity.rest, SEQUENCE)?;
    let key = next(subject.rest, SEQUENCE)?;

    let begins = piece(validity.content)?;
    let ends = piece(begins.rest)?;
    if !ends.rest.is_empty() {
        return None;
    }
    Some(Read {
        begins: time(&begins)?,
        ends: time(&ends)?,
        key: key.whole,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::made::Authority;

    /// A piece with a short length.
    fn short(tag: u8, content: &[u8]) -> Vec<u8> {
        let mut piece = vec![tag, u8::try_from(content.len()).unwrap()];
        piece.extend_from_slice(content);
        piece
    }

    /// A certificate that has only what is read here.
    fn bare(ends: &[u8]) -> Vec<u8> {
        let validity = [short(UTC_TIME, b"260101000000Z"), ends.to_vec()].concat();
        let signed = [
            short(VERSION, &short(INTEGER, &[2])),
            short(INTEGER, &[1]),
            short(SEQUENCE, &[]),
            short(SEQUENCE, &[]),
            short(SEQUENCE, &validity),
            short(SEQUENCE, &[]),
            short(SEQUENCE, &[7, 7]),
        ]
        .concat();
        short(SEQUENCE, &short(SEQUENCE, &signed))
    }

    #[test]
    fn the_end_and_the_key_of_a_real_certificate() {
        let authority = Authority::new("root");
        // The first has two digits for its year, and the second has four.
        for (ends, second) in [(1_798_160_523, false), (67_090_118_400, true)] {
            let made = authority.issue("pbx.example", 1_700_000_000, ends);
            let read = certificate(&made.der[0]).unwrap();
            assert_eq!((read.begins, read.ends), (1_700_000_000, ends));
            assert_eq!(read.key, made.public_key());
            let tag = if second { GENERALIZED_TIME } else { UTC_TIME };
            let written = [&[tag][..], if second { b"\x0f4096" } else { b"\x0d2612" }].concat();
            let mut found = made.der[0].windows(written.len());
            assert!(found.any(|window| window == written));
        }
    }

    #[test]
    fn both_ways_to_write_a_time() {
        let read = |ends: &[u8]| certificate(&bare(ends)).map(|read| read.ends);
        assert_eq!(
            read(&short(UTC_TIME, b"261225010203Z")),
            Some(1_798_160_523)
        );
        assert_eq!(
            read(&short(UTC_TIME, b"491231235959Z")),
            Some(2_524_607_999)
        );
        assert_eq!(read(&short(UTC_TIME, b"991231235959Z")), Some(946_684_799));
        assert_eq!(
            read(&short(GENERALIZED_TIME, b"20500101000000Z")),
            Some(2_524_608_000)
        );
        for none in [
            &b"2612250102Z"[..],
            b"261225010203",
            b"261225010203+",
            b"2612250102030Z",
            b"26122501020 Z",
            b"261325010203Z",
            b"691231235959Z",
        ] {
            assert_eq!(read(&short(UTC_TIME, none)), None, "{none:?}");
        }
        assert_eq!(read(&short(GENERALIZED_TIME, b"261225010203Z")), None);
        assert_eq!(read(&short(INTEGER, b"261225010203Z")), None);
        let good = bare(&short(UTC_TIME, b"261225010203Z"));
        assert_eq!(certificate(&good).unwrap().key, short(SEQUENCE, &[7, 7]));
    }

    #[test]
    fn nothing_else_is_a_certificate() {
        let good = bare(&short(UTC_TIME, b"261225010203Z"));
        assert!(certificate(&good).is_some());
        // Cut off anywhere, or with something after it.
        for length in 0..good.len() {
            assert_eq!(certificate(&good[..length]), None, "{length}");
        }
        assert_eq!(certificate(&[&good[..], &[0]].concat()), None);
        // A length in the long form that the short form could say, one with a zero in front, one
        // without an end, and one that is longer than everything.
        let inner = &good[2..];
        let length = u8::try_from(inner.len()).unwrap();
        for wrong in [
            vec![SEQUENCE, 0x81, length],
            vec![SEQUENCE, 0x82, 0, length],
            vec![SEQUENCE, 0x80],
            vec![SEQUENCE, 0x85, 0, 0, 0, 0, length],
            vec![SEQUENCE, length + 1],
            vec![0x3f, length],
        ] {
            assert_eq!(
                certificate(&[&wrong[..], inner].concat()),
                None,
                "{wrong:?}"
            );
        }
        // The long form where it is needed.
        let long = [&[SEQUENCE, 0x81, 0x80][..], &[0; 0x80]].concat();
        assert_eq!(piece(&long).unwrap().content.len(), 0x80);
        // A piece is missing, and a third time.
        let two = [
            short(UTC_TIME, b"260101000000Z"),
            short(UTC_TIME, b"261225010203Z"),
        ]
        .concat();
        let three = [&two[..], &short(UTC_TIME, b"261225010203Z")].concat();
        for validity in [&two[..15], &three[..]] {
            let signed = [
                short(INTEGER, &[1]),
                short(SEQUENCE, &[]),
                short(SEQUENCE, &[]),
                short(SEQUENCE, validity),
                short(SEQUENCE, &[]),
                short(SEQUENCE, &[]),
            ]
            .concat();
            assert_eq!(
                certificate(&short(SEQUENCE, &short(SEQUENCE, &signed))),
                None
            );
        }
    }
}
