//! The request that opens a WebSocket, as the front reads it, and what it answers.
//!
//! There is one address, `/ws`, and few ways to ask for it. Whatever is not one of them is
//! refused, because an app and a browser both ask in the same words each time. Who somebody is,
//! is only taken out of the request here. Whether they may come in is for the engine.

use std::fmt::Write as _;

use preface::app::{Answer, Who, is_word};

/// The longest request that is read.
pub const LONGEST: usize = 8 * 1024;
/// The characters of a ticket: 256 bits in base64url.
pub const TICKET: usize = 43;

const LINE: &str = "GET /ws HTTP/1.1";
const TICKET_IS: &str = "rusterisk.ticket.";
/// RFC 6455, 1.3. It shows that whoever answers knows what a WebSocket is.
const KNOWS: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// A request that is one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opening {
    pub who: Who,
    /// Their part of the proof that we know what a WebSocket is. It is no secret.
    key: String,
}

/// Why it is refused before the engine is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// It is not how an app or a page asks. 400.
    NotOurs,
    /// It shows neither a key nor a ticket, or both. 401.
    Unknown,
    /// A browser that does not say from which page it comes. 403.
    Forbidden,
}

/// Whether a request asks for the WebSocket. `None`: too little of it has come to say it.
///
/// Every other request is for the server, which knows no such address.
pub fn is_meant(bytes: &[u8]) -> Option<bool> {
    const BEGIN: &[u8] = b"GET /ws";
    let (begin, next) = match bytes.split_at_checked(BEGIN.len()) {
        Some((begin, rest)) => (begin, rest.first()),
        None => (bytes, None),
    };
    if !BEGIN.starts_with(begin) {
        return Some(false);
    }
    next.map(|next| matches!(next, b' ' | b'?'))
}

/// Reads what has come so far. `Ok(None)`: the end is still missing. Nothing may come behind the
/// request, because whoever asks has to wait for the answer.
pub fn read(bytes: &[u8]) -> Result<Option<Opening>, Refused> {
    let end = bytes.windows(4).position(|four| four == b"\r\n\r\n");
    let Some(end) = end else {
        return match bytes.len() < LONGEST {
            true => Ok(None),
            false => Err(Refused::NotOurs),
        };
    };
    if end + 4 != bytes.len() || bytes.len() > LONGEST {
        return Err(Refused::NotOurs);
    }
    let head = bytes.get(..end).and_then(|head| str::from_utf8(head).ok());
    let head = head.ok_or(Refused::NotOurs)?;
    parse(head).map(Some)
}

/// What the lines of the head say, as far as it matters.
#[derive(Default)]
struct Said<'a> {
    hosts: usize,
    upgrades: bool,
    to_a_websocket: bool,
    versions: Vec<&'a str>,
    keys: Vec<&'a str>,
    protocols: Vec<&'a str>,
    origins: Vec<&'a str>,
    authorizations: Vec<&'a str>,
}

fn parse(head: &str) -> Result<Opening, Refused> {
    let mut lines = head.split("\r\n");
    if lines.next() != Some(LINE) {
        return Err(Refused::NotOurs);
    }
    let mut said = Said::default();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(Refused::NotOurs)?;
        // That is also how a line that goes on in the next one is found: it begins with a space.
        let is_name = is_word(name) && !name.contains(['(', ')', ',', '/', ';', '"', '@']);
        let is_plain = value.bytes().all(|it| matches!(it, b' '..=b'~' | b'\t'));
        if !is_name || !is_plain {
            return Err(Refused::NotOurs);
        }
        said.takes(name, value.trim_matches([' ', '\t']))?;
    }
    said.opening()
}

fn items(list: &str) -> impl Iterator<Item = &str> {
    let items = list.split(',').map(|item| item.trim_matches([' ', '\t']));
    items.filter(|item| !item.is_empty())
}

impl<'a> Said<'a> {
    fn takes(&mut self, name: &str, value: &'a str) -> Result<(), Refused> {
        let says = |what: &str| items(value).any(|item| item.eq_ignore_ascii_case(what));
        match name.to_ascii_lowercase().as_str() {
            "host" => self.hosts += 1,
            "connection" => self.upgrades |= says("upgrade"),
            "upgrade" => self.to_a_websocket |= says("websocket"),
            "sec-websocket-version" => self.versions.push(value),
            "sec-websocket-key" => self.keys.push(value),
            "sec-websocket-protocol" => self.protocols.extend(items(value)),
            "origin" => self.origins.push(value),
            "authorization" => self.authorizations.push(value),
            "content-length" if value == "0" => {}
            // Such a request has no body. If one said so, two could disagree where it ends.
            "content-length" | "transfer-encoding" => return Err(Refused::NotOurs),
            _ => {}
        }
        Ok(())
    }

    fn opening(self) -> Result<Opening, Refused> {
        let asks = self.hosts == 1 && self.upgrades && self.to_a_websocket;
        let ([key], ["13"], true) = (&self.keys[..], &self.versions[..], asks) else {
            return Err(Refused::NotOurs);
        };
        let (sip, tickets): (Vec<&str>, Vec<&str>) =
            self.protocols.iter().partition(|it| **it == "sip");
        if !is_key(key) || sip.len() != 1 || tickets.len() > 1 {
            return Err(Refused::NotOurs);
        }
        let who = match (&tickets[..], &self.authorizations[..]) {
            ([ticket], authorizations) => {
                let ticket = ticket.strip_prefix(TICKET_IS).filter(|it| is_ticket(it));
                let ticket = ticket.ok_or(Refused::NotOurs)?;
                let [origin] = &self.origins[..] else {
                    return Err(Refused::Forbidden);
                };
                if !is_word(origin) {
                    return Err(Refused::Forbidden);
                }
                if !authorizations.is_empty() {
                    return Err(Refused::Unknown);
                }
                Who::Browser {
                    origin: (*origin).into(),
                    ticket: ticket.into(),
                }
            }
            // Some apps send an address of a page as well. It says nothing.
            (_, [shown]) => {
                let (scheme, key) = shown.split_once(' ').ok_or(Refused::Unknown)?;
                if !scheme.eq_ignore_ascii_case("bearer") || !is_word(key) {
                    return Err(Refused::Unknown);
                }
                Who::App { key: key.into() }
            }
            _ => return Err(Refused::Unknown),
        };
        let key = (*key).into();
        Ok(Opening { who, key })
    }
}

/// 16 bytes in base64.
fn is_key(key: &str) -> bool {
    let letters = key.strip_suffix("==").unwrap_or_default().as_bytes();
    letters.len() == 22 && letters.iter().all(|letter| LETTERS.contains(letter))
}

fn is_ticket(ticket: &str) -> bool {
    let is_letter = |it: u8| it.is_ascii_alphanumeric() || matches!(it, b'-' | b'_');
    ticket.len() == TICKET && ticket.bytes().all(is_letter)
}

impl Opening {
    /// The SHA-1 of this text goes into [`Self::yes`]. It protects nothing.
    pub fn to_hash(&self) -> String {
        format!("{}{KNOWS}", self.key)
    }

    /// From here on there are only frames.
    pub fn yes(sha1: [u8; 20]) -> String {
        format!(
            "HTTP/1.1 101 Switching Protocols\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Accept: {}\r\n\
             Sec-WebSocket-Protocol: sip\r\n\r\n",
            base64(&sha1),
        )
    }
}

/// The answer to a request that is refused here. The connection ends behind it.
pub fn no(refused: Refused) -> String {
    match refused {
        Refused::NotOurs => answer("400 Bad Request", ""),
        Refused::Unknown => refusal(Answer::Unknown).unwrap_or_default(),
        Refused::Forbidden => refusal(Answer::Forbidden).unwrap_or_default(),
    }
}

/// The answer to a request that the engine refuses. `None`: it does not refuse it.
pub fn refusal(engine: Answer) -> Option<String> {
    Some(match engine {
        Answer::ComeIn => return None,
        Answer::Unknown => answer("401 Unauthorized", "WWW-Authenticate: Bearer\r\n"),
        Answer::Forbidden => answer("403 Forbidden", ""),
        Answer::TooMany => answer("429 Too Many Requests", "Retry-After: 60\r\n"),
        Answer::NotNow => answer("503 Service Unavailable", "Retry-After: 5\r\n"),
    })
}

fn answer(status: &str, more: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\n{more}\
         Cache-Control: no-store\r\n\
         Content-Length: 0\r\n\
         Connection: close\r\n\r\n"
    )
}

fn base64(bytes: &[u8]) -> String {
    let mut text = String::new();
    for three in bytes.chunks(3) {
        let number = |sum: u32, at: usize| sum << 8 | three.get(at).map_or(0, |it| u32::from(*it));
        let bits = (0..3).fold(0, number);
        for at in 0..4_usize {
            let six = bits >> (18 - 6 * at) & 63;
            let letter = usize::try_from(six).ok().and_then(|six| LETTERS.get(six));
            let letter = letter.filter(|_| at <= three.len());
            let _ = text.write_char(letter.map_or('=', |letter| char::from(*letter)));
        }
    }
    text
}

#[cfg(test)]
mod tests;
