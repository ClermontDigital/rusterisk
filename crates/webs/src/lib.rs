//! What goes through a WebSocket (RFC 6455), as the side that was called has it.
//!
//! The front sees to the request that opens it, see [`opening`]. From then on there are frames, and
//! they are for the engine: what comes is put together to messages, and what goes out gets its
//! header. No sockets are in here, and no clock.
//!
//! Nothing that somebody sends makes this keep more than one message of the length that is
//! allowed, and whatever is against the rules ends the connection.

#[cfg(any(test, feature = "testing"))]
pub mod browser;
pub mod opening;

use std::{error::Error, fmt};

/// The longest frame that says something about the connection itself.
const CONTROL: usize = 125;
/// The first two bytes, a long length, and the mask.
const HEADER: usize = 14;
const LAST: u8 = 0x80;
const IS_MASKED: u8 = 0x80;

/// Why we close a connection (RFC 6455, 7.4.1). Codes from 4000 are ours.
pub mod code {
    pub const DONE: u16 = 1000;
    pub const GOING_AWAY: u16 = 1001;
    pub const AGAINST_THE_RULES: u16 = 1002;
    pub const NO_TEXT: u16 = 1007;
    pub const TOO_LONG: u16 = 1009;
    /// A page says that somebody has left it for good.
    pub const LEFT: u16 = 4000;
    /// Another page of the same person is the phone now. This one must not come back by itself.
    pub const REPLACED: u16 = 4001;
}

/// Something that has come whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Got {
    /// Text or bytes. SIP comes as either (RFC 7118, 4.2).
    Message(Vec<u8>),
    /// Wants a pong with the same content.
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    /// Nothing comes after it. `None`: they say no reason.
    Close(Option<u16>),
}

/// The connection is of no use any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrong {
    AgainstTheRules,
    NoText,
    TooLong,
}

impl Wrong {
    /// What they are told.
    pub fn code(self) -> u16 {
        match self {
            Self::AgainstTheRules => code::AGAINST_THE_RULES,
            Self::NoText => code::NO_TEXT,
            Self::TooLong => code::TOO_LONG,
        }
    }
}

impl fmt::Display for Wrong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AgainstTheRules => "a frame that nobody may send",
            Self::NoText => "text that is none",
            Self::TooLong => "a message that is too long",
        })
    }
}

impl Error for Wrong {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    More,
    Text,
    Bytes,
    Close,
    Ping,
    Pong,
}

impl Kind {
    fn read(number: u8) -> Option<Self> {
        Some(match number {
            0 => Self::More,
            1 => Self::Text,
            2 => Self::Bytes,
            8 => Self::Close,
            9 => Self::Ping,
            10 => Self::Pong,
            _ => return None,
        })
    }

    fn number(self) -> u8 {
        match self {
            Self::More => 0,
            Self::Text => 1,
            Self::Bytes => 2,
            Self::Close => 8,
            Self::Ping => 9,
            Self::Pong => 10,
        }
    }

    fn is_control(self) -> bool {
        matches!(self, Self::Close | Self::Ping | Self::Pong)
    }
}

/// A frame whose header has come.
#[derive(Debug, Clone, Copy)]
struct Frame {
    kind: Kind,
    is_last: bool,
    mask: [u8; 4],
    length: usize,
    /// How much of its content is here.
    came: usize,
}

/// What comes from a browser. A frame can come in pieces, and a message in several frames.
#[derive(Debug)]
pub struct Incoming {
    longest: usize,
    header: Vec<u8>,
    frame: Option<Frame>,
    /// The kind of a message that has begun.
    begun: Option<Kind>,
    message: Vec<u8>,
    /// What says something about the connection can come in the middle of a message.
    control: Vec<u8>,
}

impl Incoming {
    /// `longest` is how many bytes a message may have.
    pub fn new(longest: usize) -> Self {
        Self {
            longest,
            header: Vec::with_capacity(HEADER),
            frame: None,
            begun: None,
            message: Vec::new(),
            control: Vec::new(),
        }
    }

    /// Whether all that has come so far was whole.
    pub fn is_between_messages(&self) -> bool {
        self.header.is_empty() && self.frame.is_none() && self.begun.is_none()
    }

    /// Takes from the front of `bytes` until something is whole. `None`: all of it is taken, and
    /// more has to come. After an error or a `Close` nobody may ask again.
    pub fn next(&mut self, bytes: &mut &[u8]) -> Result<Option<Got>, Wrong> {
        loop {
            let Some(frame) = &mut self.frame else {
                let Some((first, rest)) = bytes.split_first() else {
                    return Ok(None);
                };
                *bytes = rest;
                self.header.push(*first);
                self.read_header()?;
                continue;
            };
            let missing = frame.length.saturating_sub(frame.came);
            let (new, rest) = bytes.split_at(missing.min(bytes.len()));
            *bytes = rest;
            let content = match frame.kind.is_control() {
                true => &mut self.control,
                false => &mut self.message,
            };
            let mask = frame.mask.iter().cycle().skip(frame.came % 4);
            content.extend(new.iter().zip(mask).map(|(byte, mask)| byte ^ mask));
            frame.came += new.len();
            if frame.came < frame.length {
                return Ok(None);
            }
            let (kind, is_last) = (frame.kind, frame.is_last);
            self.frame = None;
            if let Some(got) = self.is_whole(kind, is_last)? {
                return Ok(Some(got));
            }
        }
    }

    /// Looks at the header with each byte that comes, so a wrong one is refused as soon as it can
    /// be seen.
    fn read_header(&mut self) -> Result<(), Wrong> {
        let against = Err(Wrong::AgainstTheRules);
        let first = self.header.first().copied().unwrap_or_default();
        // Nobody has agreed on what the three bits behind the first one mean.
        let Some(kind) = Kind::read(first & 0x0f).filter(|_| first & 0x70 == 0) else {
            return against;
        };
        let is_last = first & LAST != 0;
        let is_in_order = match kind {
            Kind::More => self.begun.is_some(),
            Kind::Text | Kind::Bytes => self.begun.is_none(),
            Kind::Close | Kind::Ping | Kind::Pong => is_last,
        };
        if !is_in_order {
            return against;
        }
        let Some(second) = self.header.get(1) else {
            return Ok(());
        };
        let short = usize::from(second & !IS_MASKED);
        // A browser has to change its bytes, so that no page can write what looks like something
        // else on the way.
        if second & IS_MASKED == 0 || kind.is_control() && short > CONTROL {
            return against;
        }
        let long = match short {
            126 => 2,
            127 => 8,
            _ => 0,
        };
        let Some((long, mask)) = self
            .header
            .get(2..)
            .and_then(|it| it.split_at_checked(long))
        else {
            return Ok(());
        };
        let length = match long {
            [] => short,
            long => {
                let number = |sum: u64, byte: &u8| sum << 8 | u64::from(*byte);
                let length = long.iter().fold(0, number);
                // The shortest way to write it is the only one.
                let is_shortest = length > if long.len() == 2 { 125 } else { 0xffff };
                if !is_shortest || length > u64::MAX >> 1 {
                    return against;
                }
                usize::try_from(length).unwrap_or(usize::MAX)
            }
        };
        let room = self.longest.saturating_sub(self.message.len());
        if !kind.is_control() && length > room {
            return Err(Wrong::TooLong);
        }
        let Ok(mask) = <[u8; 4]>::try_from(mask) else {
            return Ok(());
        };
        self.header.clear();
        self.frame = Some(Frame {
            kind,
            is_last,
            mask,
            length,
            came: 0,
        });
        if matches!(kind, Kind::Text | Kind::Bytes) {
            self.begun = Some(kind);
        }
        Ok(())
    }

    fn is_whole(&mut self, kind: Kind, is_last: bool) -> Result<Option<Got>, Wrong> {
        if kind.is_control() {
            let content = std::mem::take(&mut self.control);
            return Ok(Some(match kind {
                Kind::Ping => Got::Ping(content),
                Kind::Pong => Got::Pong(content),
                _ => Got::Close(read_close(&content)?),
            }));
        }
        if !is_last {
            return Ok(None);
        }
        let message = std::mem::take(&mut self.message);
        let is_text = self.begun.take() == Some(Kind::Text);
        if is_text && std::str::from_utf8(&message).is_err() {
            return Err(Wrong::NoText);
        }
        Ok(Some(Got::Message(message)))
    }
}

/// The reason in words that can follow is for people who look for mistakes in a page.
fn read_close(content: &[u8]) -> Result<Option<u16>, Wrong> {
    let Some((code, words)) = content.split_first_chunk() else {
        return match content {
            [] => Ok(None),
            _ => Err(Wrong::AgainstTheRules),
        };
    };
    let code = u16::from_be_bytes(*code);
    // The others are never sent. Some only name what a program saw by itself.
    let is_good = matches!(code, 1000..=1003 | 1007..=1014 | 3000..=4999);
    if !is_good {
        return Err(Wrong::AgainstTheRules);
    }
    match std::str::from_utf8(words) {
        Ok(_) => Ok(Some(code)),
        Err(_) => Err(Wrong::NoText),
    }
}

/// A message of ours in one frame. SIP is text.
pub fn message(text: &str) -> Vec<u8> {
    frame(Kind::Text, text.as_bytes())
}

/// A message that is not only text goes out as bytes.
pub fn bytes(content: &[u8]) -> Vec<u8> {
    match std::str::from_utf8(content) {
        Ok(text) => message(text),
        Err(_) => frame(Kind::Bytes, content),
    }
}

/// Whoever is there answers with the same content. More than 125 bytes are left out.
pub fn ping(content: &[u8]) -> Vec<u8> {
    control(Kind::Ping, content)
}

/// The answer to a ping.
pub fn pong(content: &[u8]) -> Vec<u8> {
    control(Kind::Pong, content)
}

/// Nothing may follow it.
pub fn close(code: u16) -> Vec<u8> {
    control(Kind::Close, &code.to_be_bytes())
}

fn control(kind: Kind, content: &[u8]) -> Vec<u8> {
    frame(kind, content.get(..CONTROL).unwrap_or(content))
}

fn frame(kind: Kind, content: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(HEADER + content.len());
    begin(&mut frame, kind, content.len(), 0);
    frame.extend_from_slice(content);
    frame
}

/// The header up to the mask.
fn begin(frame: &mut Vec<u8>, kind: Kind, length: usize, mask: u8) {
    frame.push(LAST | kind.number());
    match (u8::try_from(length), u16::try_from(length)) {
        (Ok(short @ 0..=125), _) => frame.push(mask | short),
        (_, Ok(long)) => {
            frame.push(mask | 126);
            frame.extend(long.to_be_bytes());
        }
        _ => {
            frame.push(mask | 127);
            frame.extend((length as u64).to_be_bytes());
        }
    }
}

#[cfg(test)]
mod tests;
