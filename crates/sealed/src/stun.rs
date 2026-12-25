//! The questions by which both sides find a way to each other: as much of STUN (RFC 8489) as the
//! short side of ICE needs (RFC 8445, "lite"), and the one question that we ask ourselves.
//!
//! Whatever is not signed as it should be is nothing to us and gets no reply.

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    str,
};

use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use subtle::ConstantTimeEq;

const HEADER: usize = 20;
const COOKIE: [u8; 4] = [0x21, 0x12, 0xa4, 0x42];
const QUESTION: u16 = 0x0001;
const ANSWER: u16 = 0x0101;

const USER: u16 = 0x0006;
const SIGNATURE: u16 = 0x0008;
const SEEN_AT: u16 = 0x0020;
const PRIORITY: u16 = 0x0024;
const NOMINATES: u16 = 0x0025;
const FINGERPRINT: u16 = 0x8028;
const IS_CONTROLLED: u16 = 0x8029;
/// Attributes from here on can be skipped by whoever does not know them.
const CAN_BE_SKIPPED: u16 = 0x8000;

const TAG: usize = 20;
/// The checksum is changed by this, so that nobody else has the same one behind a packet.
const STUN: u32 = 0x5354_554e;

pub type Id = [u8; 12];

/// Whether this is meant to be a question or an answer. The first two bits and the cookie say so.
pub fn is_stun(packet: &[u8]) -> bool {
    packet.first().is_some_and(|first| *first < 4) && packet.get(4..8) == Some(&COOKIE)
}

/// A question or an answer that is in order. Who it is from says only the signature.
#[derive(Debug, Clone, Copy)]
pub struct Message<'a> {
    pub id: Id,
    pub kind: Kind<'a>,
    /// Everything in front of the signature.
    signed: &'a [u8],
    tag: &'a [u8; TAG],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind<'a> {
    Question {
        /// Of whoever is asked, and of whoever asks.
        names: (&'a str, &'a str),
        /// The side that decides wants to use this way.
        nominates: bool,
    },
    Answer,
}

impl<'a> Message<'a> {
    pub fn read(packet: &'a [u8]) -> Option<Self> {
        let (kind, id) = head(packet)?;
        let mut names = None;
        let mut nominates = false;
        let mut at = HEADER;
        let (signed, tag) = loop {
            let (what, value, next) = attribute(packet, at)?;
            match what {
                SIGNATURE => break (packet.get(..at)?, value.try_into().ok()?),
                USER => names = str::from_utf8(value).ok()?.split_once(':'),
                NOMINATES => nominates = true,
                PRIORITY | SEEN_AT => {}
                CAN_BE_SKIPPED.. => {}
                _ => return None,
            }
            at = next;
        };
        is_whole(packet).then_some(())?;
        let kind = match kind {
            QUESTION => Kind::Question {
                names: names?,
                nominates,
            },
            _ => Kind::Answer,
        };
        Some(Self {
            id,
            kind,
            signed,
            tag,
        })
    }

    pub fn is_signed(&self, password: &str) -> bool {
        sign(self.signed, password).ct_eq(self.tag).into()
    }
}

/// What it is and its number, if its length is right.
fn head(packet: &[u8]) -> Option<(u16, Id)> {
    let kind = number(packet, 0)?;
    let is_known = matches!(kind, QUESTION | ANSWER) && packet.get(4..8) == Some(&COOKIE);
    let length = usize::from(number(packet, 2)?);
    let is_good = is_known && length % 4 == 0 && packet.len() == HEADER + length;
    is_good.then_some((kind, *packet.get(8..)?.first_chunk()?))
}

/// The one that begins there, and where the next one does.
fn attribute(packet: &[u8], at: usize) -> Option<(u16, &[u8], usize)> {
    let length = usize::from(number(packet, at + 2)?);
    let value = packet.get(at + 4..at + 4 + length)?;
    Some((
        number(packet, at)?,
        value,
        at + 4 + length.next_multiple_of(4),
    ))
}

/// Whether the checksum ends it, and is right.
fn is_whole(packet: &[u8]) -> bool {
    let Some((front, last)) = packet.split_last_chunk::<8>() else {
        return false;
    };
    attribute(last, 0).is_some_and(|(what, value, _)| {
        what == FINGERPRINT && value == checksum(front).to_be_bytes()
    })
}

fn number(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// The length at the beginning counts the signature, but nothing behind it.
fn sign(front: &[u8], password: &str) -> [u8; TAG] {
    let mut mac = <Hmac<Sha1> as KeyInit>::new_from_slice(password.as_bytes())
        .expect("a key of any length will do");
    let (kind, rest) = front.split_at_checked(2).unwrap_or_default();
    mac.update(kind);
    mac.update(&length(front.len() + 4 + TAG));
    mac.update(rest.get(2..).unwrap_or_default());
    mac.finalize().into_bytes().into()
}

/// CRC-32. The length at the beginning counts it already.
fn checksum(front: &[u8]) -> u32 {
    let crc = front.iter().fold(u32::MAX, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            crc >> 1 ^ if crc & 1 == 1 { 0xedb8_8320 } else { 0 }
        })
    });
    !crc ^ STUN
}

fn length(whole: usize) -> [u8; 2] {
    let length = whole.saturating_sub(HEADER);
    u16::try_from(length).unwrap_or(u16::MAX).to_be_bytes()
}

/// Our yes: from there it came to us. Signed with our own password, as the question was.
pub fn answer(id: Id, seen_at: SocketAddr, password: &str) -> Vec<u8> {
    let mut packet = begin(ANSWER, id);
    let hidden = COOKIE.iter().chain(&id);
    let port = seen_at.port().to_be_bytes();
    let (family, address) = match seen_at.ip().to_canonical() {
        IpAddr::V4(ip) => (1, ip.octets().to_vec()),
        IpAddr::V6(ip) => (2, ip.octets().to_vec()),
    };
    let mut value = vec![0, family];
    value.extend(port.iter().zip(&COOKIE).map(|(a, b)| a ^ b));
    value.extend(address.iter().zip(hidden).map(|(a, b)| a ^ b));
    add(&mut packet, SEEN_AT, &value);
    end(packet, password)
}

/// Our own question, to see whether anybody is there who knows the call. It is signed with the
/// password of whoever is asked, and so is the answer.
pub fn ask(id: Id, (theirs, ours): (&str, &str), password: &str) -> Vec<u8> {
    let mut packet = begin(QUESTION, id);
    add(&mut packet, USER, format!("{theirs}:{ours}").as_bytes());
    // A way that they have found, which is what this says (RFC 8445, 5.1.2.1), as if it was the
    // first one of ours.
    let priority: u32 = 110 << 24 | 0xffff << 8 | 0xff;
    add(&mut packet, PRIORITY, &priority.to_be_bytes());
    // They decide. The value only counts if both want to.
    add(
        &mut packet,
        IS_CONTROLLED,
        id.first_chunk::<8>().unwrap_or(&[0; 8]),
    );
    end(packet, password)
}

/// The question of the side that decides, which a browser is.
#[cfg(any(test, feature = "testing"))]
pub fn question(id: Id, (theirs, ours): (&str, &str), password: &str, nominates: bool) -> Vec<u8> {
    const DECIDES: u16 = 0x802a;
    let mut packet = begin(QUESTION, id);
    add(&mut packet, USER, format!("{theirs}:{ours}").as_bytes());
    add(&mut packet, PRIORITY, &[0x6e, 0, 1, 0xff]);
    add(&mut packet, DECIDES, &[9; 8]);
    if nominates {
        add(&mut packet, NOMINATES, &[]);
    }
    end(packet, password)
}

fn begin(kind: u16, id: Id) -> Vec<u8> {
    let mut packet = Vec::with_capacity(128);
    packet.extend(kind.to_be_bytes());
    packet.extend([0; 2]);
    packet.extend(COOKIE);
    packet.extend(id);
    packet
}

fn add(packet: &mut Vec<u8>, what: u16, value: &[u8]) {
    let length = u16::try_from(value.len()).unwrap_or(u16::MAX);
    packet.extend(what.to_be_bytes());
    packet.extend(length.to_be_bytes());
    packet.extend(value);
    packet.resize(packet.len().next_multiple_of(4), 0);
}

/// Signs it, and puts the checksum behind it.
fn end(mut packet: Vec<u8>, password: &str) -> Vec<u8> {
    let tag = sign(&packet, password);
    add(&mut packet, SIGNATURE, &tag);
    let whole = length(packet.len() + 8);
    for (byte, value) in packet.iter_mut().skip(2).zip(whole) {
        *byte = value;
    }
    let sum = checksum(&packet).to_be_bytes();
    add(&mut packet, FINGERPRINT, &sum);
    packet
}

/// Where an answer says that the question came from.
pub fn seen_at(packet: &[u8]) -> Option<SocketAddr> {
    let (_, id) = head(packet)?;
    let mut at = HEADER;
    let value = loop {
        let (what, value, next) = attribute(packet, at)?;
        if what == SEEN_AT {
            break value;
        }
        at = next;
    };
    let port = number(value, 2)? ^ number(&COOKIE, 0)?;
    let hidden: Vec<u8> = COOKIE.iter().chain(&id).copied().collect();
    let address = value.get(4..)?.iter().zip(&hidden).map(|(a, b)| a ^ b);
    let address: Vec<u8> = address.collect();
    let ip = match value.get(1)? {
        1 => Ipv4Addr::from(<[u8; 4]>::try_from(address).ok()?).into(),
        2 => Ipv6Addr::from(<[u8; 16]>::try_from(address).ok()?).into(),
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

#[cfg(test)]
mod tests;
