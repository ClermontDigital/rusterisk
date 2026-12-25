//! The line in front of a connection of an app or of a page, and the engine's answer to it.
//!
//! ```text
//! 1 192.0.2.1 50000 1.3 app 6f0c...
//! 1 192.0.2.1 50000 1.3 browser https://office.example.com 3q2-...
//! ok
//! ```
//!
//! The front has read the request and refused what is none. Whether somebody may come in is for
//! the engine alone: it knows the keys, the tickets and the addresses of the pages. Nothing else
//! goes through the connection until it has said `ok`, and only then does the client hear yes.

use std::fmt::{self, Debug, Formatter};

use crate::{NoPreface, Preface, begin, parse_client};

/// With the line feed.
pub const LONGEST: usize = 1024;
/// The longest answer, with the line feed.
pub const LONGEST_ANSWER: usize = 4;

/// What they show of themselves. Nobody has looked yet whether it is good.
#[derive(Clone, PartialEq, Eq)]
pub enum Who {
    App {
        key: String,
    },
    /// The address of the page comes from the browser, and the ticket from the page.
    Browser {
        origin: String,
        ticket: String,
    },
}

/// A key and a ticket open the door, so they are never written down.
impl Debug for Who {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::App { .. } => f.write_str("App(hidden)"),
            Self::Browser { origin, .. } => write!(f, "Browser({origin:?}, hidden)"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Visitor {
    pub preface: Preface,
    pub who: Who,
}

/// Whether a word can stand in the line: a space ends it, and so does a line feed.
pub fn is_word(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_graphic())
}

/// `None`: a word cannot stand in the line, or it would be too long. Then nobody may come in.
pub fn write(visitor: &Visitor) -> Option<String> {
    let words = match &visitor.who {
        Who::App { key } => vec!["app", key],
        Who::Browser { origin, ticket } => vec!["browser", origin, ticket],
    };
    if !words.iter().all(|word| is_word(word)) {
        return None;
    }
    let line = format!("{} {}\n", begin(visitor.preface), words.join(" "));
    (line.len() <= LONGEST).then_some(line)
}

/// Reads what has come so far. `Ok(None)`: the end of the line is still missing. Nothing may come
/// behind the line, because the front waits for the answer.
pub fn read(bytes: &[u8]) -> Result<Option<Visitor>, NoPreface> {
    let Some(end) = bytes.iter().position(|byte| *byte == b'\n') else {
        return match bytes.len() < LONGEST {
            true => Ok(None),
            false => Err(NoPreface),
        };
    };
    if end + 1 != bytes.len() || bytes.len() > LONGEST {
        return Err(NoPreface);
    }
    let line = str::from_utf8(bytes).map_err(|_| NoPreface)?;
    let visitor = parse(line.trim_end_matches('\n')).ok_or(NoPreface)?;
    // So there is one form only.
    match write(&visitor).as_deref() == Some(line) {
        true => Ok(Some(visitor)),
        false => Err(NoPreface),
    }
}

fn parse(line: &str) -> Option<Visitor> {
    let mut words = line.split(' ').skip(1);
    let preface = parse_client(&mut words)?;
    let who = match words.next()? {
        "app" => Who::App {
            key: words.next()?.into(),
        },
        "browser" => Who::Browser {
            origin: words.next()?.into(),
            ticket: words.next()?.into(),
        },
        _ => return None,
    };
    Some(Visitor { preface, who })
}

/// What the engine says to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// From now on the bytes of the client go through.
    ComeIn,
    /// The key or the ticket is not good, or not any more.
    Unknown,
    /// A page at this address may not call here.
    Forbidden,
    /// There are too many already.
    TooMany,
    /// The engine cannot say it now.
    NotNow,
}

impl Answer {
    pub const ALL: [Self; 5] = [
        Self::ComeIn,
        Self::Unknown,
        Self::Forbidden,
        Self::TooMany,
        Self::NotNow,
    ];

    /// With the line feed.
    pub fn line(self) -> &'static str {
        match self {
            Self::ComeIn => "ok\n",
            Self::Unknown => "401\n",
            Self::Forbidden => "403\n",
            Self::TooMany => "429\n",
            Self::NotNow => "503\n",
        }
    }

    /// Reads what has come so far, and how many bytes it has. An engine that has let somebody in
    /// can say something at once. `Ok(None)`: the end is still missing.
    pub fn read(bytes: &[u8]) -> Result<Option<(Self, usize)>, NoPreface> {
        let known = |answer: &Self| bytes.starts_with(answer.line().as_bytes());
        if let Some(answer) = Self::ALL.into_iter().find(known) {
            return Ok(Some((answer, answer.line().len())));
        }
        let begins = |answer: &Self| answer.line().as_bytes().starts_with(bytes);
        match Self::ALL.iter().any(begins) {
            true => Ok(None),
            false => Err(NoPreface),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tls;

    const KEY: &str = "6f0c6d1e2b3a4978";

    fn visitor(tls: Tls, who: Who) -> Visitor {
        let client = "192.0.2.1:50000".parse().unwrap();
        let preface = Preface { client, tls };
        Visitor { preface, who }
    }

    fn app(key: &str) -> Who {
        Who::App { key: key.into() }
    }

    fn browser(origin: &str, ticket: &str) -> Who {
        Who::Browser {
            origin: origin.into(),
            ticket: ticket.into(),
        }
    }

    #[test]
    fn what_is_written_can_be_read() {
        let page = browser("https://office.example.com", "3q2-_x");
        for (visitor, text) in [
            (
                visitor(Tls::V1_3, app(KEY)),
                "1 192.0.2.1 50000 1.3 app 6f0c6d1e2b3a4978\n",
            ),
            (
                visitor(Tls::V1_2, page),
                "1 192.0.2.1 50000 1.2 browser https://office.example.com 3q2-_x\n",
            ),
        ] {
            assert_eq!(write(&visitor).as_deref(), Some(text));
            assert_eq!(read(text.as_bytes()), Ok(Some(visitor)));
            for end in 0..text.len() {
                assert_eq!(read(&text.as_bytes()[..end]), Ok(None), "{end}");
            }
            // The front waits for the answer.
            let more = format!("{text}x");
            assert_eq!(read(more.as_bytes()), Err(NoPreface));
        }
    }

    #[test]
    fn nothing_else_is_read() {
        for line in [
            "",
            "1 192.0.2.1 50000 1.3",
            "1 192.0.2.1 50000 1.3 ",
            "1 192.0.2.1 50000 1.3 app",
            "1 192.0.2.1 50000 1.3 app ",
            "1 192.0.2.1 50000 1.3 app a b",
            "1 192.0.2.1 50000 1.3 App a",
            "1 192.0.2.1 50000 1.3 phone a",
            "1 192.0.2.1 50000 1.3 app a\r",
            "1 192.0.2.1 50000 1.3 app ä",
            "1 192.0.2.1 50000 1.3  app a",
            "1 192.0.2.1 50000 1.3 browser a",
            "1 192.0.2.1 50000 1.3 browser  a",
            "1 192.0.2.1 50000 1.3 browser a b c",
            "2 192.0.2.1 50000 1.3 app a",
            "1 192.0.2.1 050000 1.3 app a",
            "1 192.0.2.1 50000 1.1 app a",
        ] {
            let text = format!("{line}\n");
            assert_eq!(read(text.as_bytes()), Err(NoPreface), "{line}");
        }
    }

    /// A word with a space in it would be read as two.
    #[test]
    fn what_would_be_read_as_something_else_is_not_written() {
        for word in ["", " ", "a b", "a\nb", "a\r", "ä", "a\0"] {
            assert_eq!(write(&visitor(Tls::V1_3, app(word))), None, "{word:?}");
            let who = browser(word, "ticket");
            assert_eq!(write(&visitor(Tls::V1_3, who)), None, "{word:?}");
            let who = browser("https://a.example", word);
            assert_eq!(write(&visitor(Tls::V1_3, who)), None, "{word:?}");
        }
    }

    #[test]
    fn a_line_has_an_end() {
        let rest = "1 192.0.2.1 50000 1.3 app \n".len();
        let longest = visitor(Tls::V1_3, app(&"k".repeat(LONGEST - rest)));
        let text = write(&longest).unwrap();
        assert_eq!(text.len(), LONGEST);
        assert_eq!(read(text.as_bytes()), Ok(Some(longest)));
        let longer = visitor(Tls::V1_3, app(&"k".repeat(LONGEST - rest + 1)));
        assert_eq!(write(&longer), None);
        assert_eq!(read(&[b'1'; LONGEST - 1]), Ok(None));
        assert_eq!(read(&[b'1'; LONGEST]), Err(NoPreface));
        let late = [&[b'1'; LONGEST][..], b"\n"].concat();
        assert_eq!(read(&late), Err(NoPreface));
    }

    #[test]
    fn answers() {
        for answer in Answer::ALL {
            let line = answer.line().as_bytes();
            assert!(line.len() <= LONGEST_ANSWER);
            assert_eq!(Answer::read(line), Ok(Some((answer, line.len()))));
            let more = [line, b"\x89\0"].concat();
            assert_eq!(Answer::read(&more), Ok(Some((answer, line.len()))));
            for end in 0..line.len() {
                assert_eq!(Answer::read(&line[..end]), Ok(None));
            }
        }
        for other in ["OK\n", "ok \n", "ok\r\n", "404\n", "\n", " ok\n", "4011\n"] {
            assert_eq!(Answer::read(other.as_bytes()), Err(NoPreface), "{other}");
        }
    }

    #[test]
    fn a_key_and_a_ticket_are_not_written_down() {
        let page = browser("https://a.example", "ticket-1");
        for who in [app(KEY), page] {
            let text = format!("{:?}", visitor(Tls::V1_3, who));
            assert!(text.contains("hidden"));
            assert!(!text.contains(KEY) && !text.contains("ticket-1"), "{text}");
        }
    }
}
