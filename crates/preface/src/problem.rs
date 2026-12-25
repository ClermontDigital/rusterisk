//! The file in which a front says what is wrong with its certificate. The front writes it, and the
//! server reads it.
//!
//! ```text
//! current_refused 2 1798117509
//! phone_unknown_root 14 1798117400
//! ends 1 1805893509
//! ```
//!
//! Each line is a word, a count since that front started, and the Unix second of the last time.
//! A word that is not there has not happened, or is not true now. The words stand in the order of
//! [`Problems`], each at most once, and there is one way to write a file. `current_refused` is
//! there while `current.pem` exists and does not pass now, whatever the reason: then it is not
//! what the front shows, or it is shown only because it was in use before it ended.
//!
//! Whoever reads it skips a word that it does not know, so that a later front can say more. It
//! believes nothing else that is not in this form. Any stranger can make a phone's word count, so
//! those are a hint and never a proof.

use std::{
    error::Error,
    fmt::{self, Display, Formatter, Write},
};

/// The whole file. What a front writes today needs less than a tenth of it.
pub const LONGEST: usize = 4096;

/// More letters than this are no word.
const LONGEST_WORD: usize = 32;

/// How often, and when last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// Since the front started. Never 0.
    pub count: u64,
    /// The Unix second of the last time. For `ends`, the second at which the certificate ends.
    pub second: u64,
}

/// What a front has to say, in the order of the file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Problems {
    /// The front has no certificate that it could use, and refuses every client. There only while
    /// that is so.
    pub no_certificate: Option<Entry>,
    /// `current.pem` is there and does not pass now, whatever the reason. Then it is not what
    /// the front shows, and the front goes on with what it had: its chain does not lead to a
    /// root that desk phones know, its key or its name does not fit, or it cannot be read. Or it
    /// is shown only because it was in use before it ended, or because a front had nothing
    /// better at its start. The log of the front has the reason. There only while that is so.
    pub current_refused: Option<Entry>,
    /// Clients that refused our certificate because they do not know its root.
    pub phone_unknown_root: Option<Entry>,
    /// Clients that refused it because it has expired, or because their own clock is wrong.
    pub phone_expired: Option<Entry>,
    /// Clients that refused it for another reason.
    pub phone_bad_certificate: Option<Entry>,
    /// When the certificate in use ends, whoever made it. Its count is always 1.
    pub ends: Option<Entry>,
}

const NO_CERTIFICATE: &str = "no_certificate";
const CURRENT_REFUSED: &str = "current_refused";
const PHONE_UNKNOWN_ROOT: &str = "phone_unknown_root";
const PHONE_EXPIRED: &str = "phone_expired";
const PHONE_BAD_CERTIFICATE: &str = "phone_bad_certificate";
const ENDS: &str = "ends";

impl Problems {
    fn all(&self) -> [(&'static str, Option<Entry>); 6] {
        [
            (NO_CERTIFICATE, self.no_certificate),
            (CURRENT_REFUSED, self.current_refused),
            (PHONE_UNKNOWN_ROOT, self.phone_unknown_root),
            (PHONE_EXPIRED, self.phone_expired),
            (PHONE_BAD_CERTIFICATE, self.phone_bad_certificate),
            (ENDS, self.ends),
        ]
    }

    /// Its place in the file, counted from 1, and where it is kept.
    fn place(&mut self, word: &str) -> Option<(usize, &mut Option<Entry>)> {
        Some(match word {
            NO_CERTIFICATE => (1, &mut self.no_certificate),
            CURRENT_REFUSED => (2, &mut self.current_refused),
            PHONE_UNKNOWN_ROOT => (3, &mut self.phone_unknown_root),
            PHONE_EXPIRED => (4, &mut self.phone_expired),
            PHONE_BAD_CERTIFICATE => (5, &mut self.phone_bad_certificate),
            ENDS => (6, &mut self.ends),
            _ => return None,
        })
    }
}

/// The file is not in its form. Nothing of it counts then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotRead;

impl Display for NotRead {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "a file of problems is not in its form")
    }
}

impl Error for NotRead {}

/// The whole file. It is empty if there is nothing to say.
pub fn write(problems: &Problems) -> String {
    let mut file = String::new();
    for (word, entry) in problems.all() {
        if let Some(Entry { count, second }) = entry {
            // A string takes everything.
            let _ = writeln!(file, "{word} {count} {second}");
        }
    }
    file
}

/// Reads a whole file. A file that was cut off is none, so every line has to end.
pub fn read(bytes: &[u8]) -> Result<Problems, NotRead> {
    if bytes.len() > LONGEST {
        return Err(NotRead);
    }
    let text = str::from_utf8(bytes).map_err(|_| NotRead)?;
    let mut problems = Problems::default();
    let mut last = 0;
    let mut rest = text;
    while !rest.is_empty() {
        let (line, after) = rest.split_once('\n').ok_or(NotRead)?;
        rest = after;
        let (word, entry) = parse(line).ok_or(NotRead)?;
        // A word of a later version.
        let Some((place, kept)) = problems.place(word) else {
            continue;
        };
        // In their order, so none comes twice.
        if place <= last || (word == ENDS && entry.count != 1) {
            return Err(NotRead);
        }
        last = place;
        *kept = Some(entry);
    }
    Ok(problems)
}

fn parse(line: &str) -> Option<(&str, Entry)> {
    let mut parts = line.split(' ');
    let word = parts.next()?;
    let is_letter = |letter: char| letter.is_ascii_lowercase() || letter == '_';
    if word.is_empty() || word.len() > LONGEST_WORD || !word.chars().all(is_letter) {
        return None;
    }
    let count = number(parts.next()?)?;
    let second = number(parts.next()?)?;
    (parts.next().is_none() && count > 0).then_some((word, Entry { count, second }))
}

/// One form only: +1 and 01 are none.
fn number(text: &str) -> Option<u64> {
    let number: u64 = text.parse().ok()?;
    (number.to_string() == text).then_some(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(count: u64, second: u64) -> Option<Entry> {
        Some(Entry { count, second })
    }

    fn all() -> Problems {
        Problems {
            no_certificate: entry(1, 1_798_117_000),
            current_refused: entry(2, 1_798_117_509),
            phone_unknown_root: entry(14, 1_798_117_400),
            phone_expired: entry(u64::MAX, u64::MAX),
            phone_bad_certificate: entry(3, 0),
            ends: entry(1, 1_805_893_509),
        }
    }

    const ALL: &str = "no_certificate 1 1798117000\n\
                       current_refused 2 1798117509\n\
                       phone_unknown_root 14 1798117400\n\
                       phone_expired 18446744073709551615 18446744073709551615\n\
                       phone_bad_certificate 3 0\n\
                       ends 1 1805893509\n";

    #[test]
    fn what_is_written_can_be_read() {
        assert_eq!(write(&all()), ALL);
        assert_eq!(read(ALL.as_bytes()), Ok(all()));
        // The largest file that a front of today can write.
        assert!(ALL.len() < LONGEST / 10);

        assert_eq!(write(&Problems::default()), "");
        assert_eq!(read(b""), Ok(Problems::default()));

        // Each word alone, and each one missing.
        for (word, _) in all().all() {
            let mut one = Problems::default();
            let mut others = all();
            *one.place(word).unwrap().1 = *all().place(word).unwrap().1;
            *others.place(word).unwrap().1 = None;
            for problems in [one, others] {
                let file = write(&problems);
                assert_eq!(read(file.as_bytes()), Ok(problems), "{file}");
            }
            assert_eq!(write(&one).lines().count(), 1);
            assert!(write(&one).starts_with(&format!("{word} ")));
            assert_eq!(write(&others).lines().count(), 5);
        }
    }

    #[test]
    fn a_word_of_a_later_version_is_skipped() {
        let expected = Problems {
            current_refused: entry(2, 1_798_117_509),
            ends: entry(1, 1_805_893_509),
            ..Problems::default()
        };
        for file in [
            "later 5 6\ncurrent_refused 2 1798117509\nends 1 1805893509\n",
            "current_refused 2 1798117509\nphone_slow 7 8\nends 1 1805893509\n",
            "current_refused 2 1798117509\nends 1 1805893509\nz 1 0\nz 1 0\n",
        ] {
            assert_eq!(read(file.as_bytes()), Ok(expected), "{file}");
        }
        let longest = format!("{} 1 1\n", "w".repeat(LONGEST_WORD));
        assert_eq!(read(longest.as_bytes()), Ok(Problems::default()));
    }

    #[test]
    fn nothing_else_is_read() {
        for file in [
            "\n",
            " \n",
            "ends 1 1805893509",
            "ends 1 1805893509\n\n",
            "\nends 1 1805893509\n",
            "ends 1 1805893509\r\n",
            "ends 1 1805893509 \n",
            " ends 1 1805893509\n",
            "ends  1 1805893509\n",
            "ends\t1 1805893509\n",
            "ends 1\n",
            "ends\n",
            "ends 1 1805893509 4\n",
            // The count of this word is always 1.
            "ends 2 1805893509\n",
            "ends 0 1805893509\n",
            "current_refused 0 1798117509\n",
            "current_refused 01 1798117509\n",
            "current_refused +1 1798117509\n",
            "current_refused -1 1798117509\n",
            "current_refused 1 01798117509\n",
            "current_refused 1 1798117509.5\n",
            "current_refused 1 0x10\n",
            "current_refused one 1798117509\n",
            "current_refused 18446744073709551616 1\n",
            "current_refused 1 18446744073709551616\n",
            // Twice, and in another order.
            "current_refused 1 1\ncurrent_refused 1 1\n",
            "ends 1 1\ncurrent_refused 1 1\n",
            "phone_expired 1 1\nphone_unknown_root 1 1\n",
            // No words.
            "Ends 1 1\n",
            "ends2 1 1\n",
            "phone-expired 1 1\n",
            "1 1 1\n",
            "wwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwww 1 1\n",
            // A good line does not make up for a bad one.
            "current_refused 1 1\nlater\n",
            "later 0 1\nends 1 1\n",
        ] {
            assert_eq!(read(file.as_bytes()), Err(NotRead), "{file:?}");
        }
        assert_eq!(read(b"ends 1 1\xff\n"), Err(NotRead));
        assert_eq!(read(b"ends 1 1\n\0"), Err(NotRead));
    }

    /// Whoever reads needs no more room than that.
    #[test]
    fn a_file_has_a_largest_size() {
        let line = "later 1 1\n";
        let fits = line.repeat(LONGEST / line.len());
        assert!(fits.len() <= LONGEST && fits.len() + line.len() > LONGEST);
        assert_eq!(read(fits.as_bytes()), Ok(Problems::default()));
        let too_long = [fits.as_str(), line].concat();
        assert_eq!(read(too_long.as_bytes()), Err(NotRead));
    }
}
