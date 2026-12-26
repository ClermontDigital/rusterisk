//! The other side, as a browser is it. Only for tests.

use crate::{IS_MASKED, Kind, LAST, begin};

fn masked(kind: Kind, content: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let mut frame = Vec::new();
    begin(&mut frame, kind, content.len(), IS_MASKED);
    frame.extend(mask);
    let mask = mask.iter().cycle();
    frame.extend(content.iter().zip(mask).map(|(byte, mask)| byte ^ mask));
    frame
}

pub fn message(text: &str, mask: [u8; 4]) -> Vec<u8> {
    masked(Kind::Text, text.as_bytes(), mask)
}

pub fn bytes(content: &[u8], mask: [u8; 4]) -> Vec<u8> {
    masked(Kind::Bytes, content, mask)
}

/// A message in several frames.
pub fn in_parts(parts: &[&[u8]], mask: [u8; 4]) -> Vec<Vec<u8>> {
    let last = parts.len().saturating_sub(1);
    let frames = parts.iter().enumerate().map(|(at, part)| {
        let kind = if at == 0 { Kind::Text } else { Kind::More };
        let mut frame = masked(kind, part, mask);
        if let Some(first) = frame.first_mut().filter(|_| at < last) {
            *first &= !LAST;
        }
        frame
    });
    frames.collect()
}

pub fn ping(content: &[u8], mask: [u8; 4]) -> Vec<u8> {
    masked(Kind::Ping, content, mask)
}

pub fn pong(content: &[u8], mask: [u8; 4]) -> Vec<u8> {
    masked(Kind::Pong, content, mask)
}

pub fn close(code: u16, words: &str, mask: [u8; 4]) -> Vec<u8> {
    let content = [&code.to_be_bytes()[..], words.as_bytes()].concat();
    masked(Kind::Close, &content, mask)
}

/// Reads one frame of ours. Gives what it says, and what is left behind it.
pub fn read(frame: &[u8]) -> Option<(crate::Got, &[u8])> {
    let (first, rest) = frame.split_first()?;
    let (short, rest) = rest.split_first()?;
    let (length, rest) = match short {
        // It is not for us to hide anything.
        0..=125 => (usize::from(*short), rest),
        126 => {
            let (long, rest) = rest.split_first_chunk()?;
            (usize::from(u16::from_be_bytes(*long)), rest)
        }
        127 => {
            let (long, rest) = rest.split_first_chunk()?;
            (usize::try_from(u64::from_be_bytes(*long)).ok()?, rest)
        }
        _ => return None,
    };
    let (content, rest) = rest.split_at_checked(length)?;
    let kind = Kind::read(first & 0x0f).filter(|_| first & 0xf0 == LAST)?;
    let content = content.to_vec();
    let got = match kind {
        Kind::More => return None,
        Kind::Text | Kind::Bytes => crate::Got::Message(content),
        Kind::Ping => crate::Got::Ping(content),
        Kind::Pong => crate::Got::Pong(content),
        Kind::Close => crate::Got::Close(crate::read_close(&content).ok()?),
    };
    Some((got, rest))
}
