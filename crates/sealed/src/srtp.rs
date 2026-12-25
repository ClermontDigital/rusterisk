//! Encrypted sound: SRTP (RFC 3711), with the one suite that every browser and every desk phone
//! has, `AES_CM_128_HMAC_SHA1_80`. The ciphers are not ours, the format of the packets is.
//!
//! What comes in is looked at in this order: its size, its header, its signature, and whether it
//! has been here before. Nothing changes before the signature has proved right, so whoever has no
//! key leaves no trace.

use aes::{
    Aes128,
    cipher::{KeyIvInit, StreamCipher},
};
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use subtle::ConstantTimeEq;

/// The signature behind each packet.
const TAG: usize = 10;
/// Of a packet of sound, without the names of others who can be heard in it.
const HEADER: usize = 12;
/// Of a report. The name of the sender ends it, and everything after that is encrypted.
const REPORT_HEADER: usize = 8;
/// The number of a report and whether it is encrypted, behind the report.
const NUMBER: usize = 4;
const IS_ENCRYPTED: u32 = 1 << 31;
/// So many sources can send with one key. A phone has one, and can take another one now and then.
const SOURCES: usize = 4;

/// What both sides know, for one of the two ways.
#[derive(Clone, PartialEq, Eq)]
pub struct Keys {
    pub key: [u8; 16],
    pub salt: [u8; 14],
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("(hidden)")
    }
}

/// What the keys for sound or for reports are made with (RFC 3711, 4.3.1).
#[derive(Clone, Copy)]
enum For {
    Sound = 0,
    Reports = 3,
}

struct Session {
    key: [u8; 16],
    salt: [u8; 14],
    signs: Hmac<Sha1>,
}

impl Session {
    fn new(keys: &Keys, what: For) -> Self {
        let first = what as u8;
        let (mut key, mut sign, mut salt) = ([0; 16], [0; 20], [0; 14]);
        for (label, out) in (first..).zip([&mut key[..], &mut sign, &mut salt]) {
            let mut start = [0; 16];
            put(&mut start, 0, &keys.salt);
            if let Some(byte) = start.get_mut(7) {
                *byte ^= label;
            }
            encrypt(&keys.key, &start, out);
        }
        Self {
            key,
            salt,
            signs: <Hmac<Sha1> as KeyInit>::new_from_slice(&sign)
                .expect("a key of any length will do"),
        }
    }

    /// The same for both ways.
    fn crypt(&self, source: u32, index: u64, body: &mut [u8]) {
        let mut start = [0; 16];
        put(&mut start, 0, &self.salt);
        let mut place = [0; 16];
        put(&mut place, 4, &source.to_be_bytes());
        // The last 48 bits of it.
        let index = index.to_be_bytes();
        put(&mut place, 8, index.get(2..).unwrap_or_default());
        for (byte, other) in start.iter_mut().zip(place) {
            *byte ^= other;
        }
        encrypt(&self.key, &start, body);
    }

    fn sign(&self, packet: &[u8], more: &[u8]) -> [u8; TAG] {
        let mut mac = self.signs.clone();
        mac.update(packet);
        mac.update(more);
        let whole = mac.finalize().into_bytes();
        let mut tag = [0; TAG];
        for (byte, value) in tag.iter_mut().zip(whole) {
            *byte = value;
        }
        tag
    }
}

/// AES in counter mode. If there are zeros in `out`, that gives the stream itself.
fn encrypt(key: &[u8; 16], start: &[u8; 16], out: &mut [u8]) {
    ctr::Ctr128BE::<Aes128>::new(key.into(), start.into()).apply_keystream(out);
}

fn put(into: &mut [u8], at: usize, bytes: &[u8]) {
    let into = into.get_mut(at..).unwrap_or_default();
    for (byte, value) in into.iter_mut().zip(bytes) {
        *byte = *value;
    }
}

/// Which packets of one source have been here.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Window {
    newest: u64,
    /// The last bit is the newest one.
    seen: u128,
}

impl Window {
    fn new(first: u64) -> Self {
        Self {
            newest: first,
            seen: 1,
        }
    }

    /// Of the packet with this number. The number has 16 bits only, so this is the nearest one to
    /// the newest (RFC 3711, 3.3.1). `None` if it would be one from before the beginning.
    fn index(&self, number: u16) -> Option<u64> {
        const HALF: u16 = 1 << 15;
        let (round, last) = (self.newest >> 16, low(self.newest));
        let round = if last < HALF && number.saturating_sub(last) > HALF {
            round.checked_sub(1)?
        } else if last >= HALF && last - HALF > number {
            round.checked_add(1)?
        } else {
            round
        };
        Some(round << 16 | u64::from(number))
    }

    /// Too old counts as seen.
    fn has(&self, index: u64) -> bool {
        match self.newest.checked_sub(index) {
            None => false,
            Some(back) if back >= u128::BITS.into() => true,
            Some(back) => self.seen >> back & 1 == 1,
        }
    }

    fn put(&mut self, index: u64) {
        match self.newest.checked_sub(index) {
            None => {
                let on = u32::try_from(index - self.newest).unwrap_or(u32::MAX);
                self.seen = self.seen.checked_shl(on).unwrap_or_default() | 1;
                self.newest = index;
            }
            Some(back) if back < u128::BITS.into() => self.seen |= 1 << back,
            Some(_) => {}
        }
    }
}

/// One for each source. The one that was heard last comes first.
#[derive(Debug, Default)]
struct Sources(Vec<(u32, Window)>);

impl Sources {
    fn find(&self, source: u32) -> Option<&Window> {
        let mut all = self.0.iter();
        all.find_map(|(known, window)| (*known == source).then_some(window))
    }

    fn put(&mut self, source: u32, index: u64) {
        let place = self.0.iter().position(|(known, _)| *known == source);
        let window = match place {
            Some(place) => {
                let (_, mut window) = self.0.remove(place);
                window.put(index);
                window
            }
            None => Window::new(index),
        };
        self.0.insert(0, (source, window));
        self.0.truncate(SOURCES);
    }

    /// The index of this packet of sound, unless it has been here.
    fn index(&self, source: u32, number: u16) -> Option<u64> {
        let Some(window) = self.find(source) else {
            return Some(number.into());
        };
        window.index(number).filter(|index| !window.has(*index))
    }
}

/// What is not encrypted at the beginning of a packet of sound.
struct Header {
    length: usize,
    number: u16,
    source: u32,
}

impl Header {
    fn read(packet: &[u8]) -> Option<Self> {
        let first = *packet.first()?;
        if first >> 6 != 2 {
            return None;
        }
        let mut length = HEADER + 4 * usize::from(first & 0xf);
        if first & 0x10 != 0 {
            let words = u16::from_be_bytes(some(packet, length + 2)?);
            length += 4 + 4 * usize::from(words);
        }
        (length <= packet.len()).then_some(())?;
        Some(Self {
            length,
            number: u16::from_be_bytes(some(packet, 2)?),
            source: u32::from_be_bytes(some(packet, 8)?),
        })
    }
}

/// For what we send.
pub struct Sealer {
    sound: Session,
    reports: Session,
    sent: Sources,
    /// Of the next report.
    next: u32,
}

impl Sealer {
    pub fn new(keys: &Keys) -> Self {
        Self {
            sound: Session::new(keys, For::Sound),
            reports: Session::new(keys, For::Reports),
            sent: Sources::default(),
            next: 0,
        }
    }

    /// `None` if this is no packet, or if one with its number has gone out already. Two of them
    /// with one key would give the sound away.
    pub fn sound(&mut self, mut packet: Vec<u8>) -> Option<Vec<u8>> {
        let Header {
            length,
            number,
            source,
        } = Header::read(&packet)?;
        // One that is pushed out of the list could come back with a number that has been used.
        let has_room = self.sent.find(source).is_some() || self.sent.0.len() < SOURCES;
        let index = self.sent.index(source, number).filter(|_| has_room)?;
        self.sent.put(source, index);
        self.sound.crypt(source, index, packet.get_mut(length..)?);
        let round = round(index);
        let tag = self.sound.sign(&packet, &round);
        packet.extend(tag);
        Some(packet)
    }

    /// `None` if this is no report, or if there can be no more of them.
    pub fn report(&mut self, mut packet: Vec<u8>) -> Option<Vec<u8>> {
        let source = u32::from_be_bytes(some(&packet, 4)?);
        let number = self.next;
        self.next = number.checked_add(1).filter(|_| number < IS_ENCRYPTED)?;
        let body = packet.get_mut(REPORT_HEADER..)?;
        self.reports.crypt(source, number.into(), body);
        packet.extend((number | IS_ENCRYPTED).to_be_bytes());
        let tag = self.reports.sign(&packet, &[]);
        packet.extend(tag);
        Some(packet)
    }
}

/// For what comes in.
pub struct Opener {
    sound: Session,
    reports: Session,
    heard: Sources,
    heard_reports: Sources,
}

impl Opener {
    pub fn new(keys: &Keys) -> Self {
        Self {
            sound: Session::new(keys, For::Sound),
            reports: Session::new(keys, For::Reports),
            heard: Sources::default(),
            heard_reports: Sources::default(),
        }
    }

    /// Opens a packet of sound where it is, and gives how long it is then. `None` if nobody with
    /// the key has sent it, or if it has been here.
    pub fn sound(&mut self, packet: &mut [u8]) -> Option<usize> {
        let signed = packet.len().checked_sub(TAG)?;
        let header = Header::read(packet.get(..signed)?)?;
        let window = self.heard.find(header.source);
        let index = window.map_or(Some(header.number.into()), |window| {
            window.index(header.number)
        })?;
        let tag = self.sound.sign(packet.get(..signed)?, &round(index));
        is_same(&tag, packet.get(signed..)?).then_some(())?;
        if window.is_some_and(|window| window.has(index)) {
            return None;
        }
        self.heard.put(header.source, index);
        let body = packet.get_mut(header.length..signed)?;
        self.sound.crypt(header.source, index, body);
        Some(signed)
    }

    /// The same for a report. One that is not encrypted is refused.
    pub fn report(&mut self, packet: &mut [u8]) -> Option<usize> {
        let signed = packet.len().checked_sub(TAG)?;
        let length = signed.checked_sub(NUMBER)?;
        (length >= REPORT_HEADER && *packet.first()? >> 6 == 2).then_some(())?;
        let tag = self.reports.sign(packet.get(..signed)?, &[]);
        is_same(&tag, packet.get(signed..)?).then_some(())?;
        let number = u32::from_be_bytes(some(packet, length)?);
        let source = u32::from_be_bytes(some(packet, 4)?);
        let index = u64::from(number & !IS_ENCRYPTED);
        let window = self.heard_reports.find(source);
        if number & IS_ENCRYPTED == 0 || window.is_some_and(|window| window.has(index)) {
            return None;
        }
        self.heard_reports.put(source, index);
        let body = packet.get_mut(REPORT_HEADER..length)?;
        self.reports.crypt(source, index, body);
        Some(length)
    }
}

/// How often the number of a packet has begun again. It is signed, but not sent.
fn round(index: u64) -> [u8; 4] {
    let round = index >> 16;
    u32::try_from(round & u64::from(u32::MAX))
        .unwrap_or_default()
        .to_be_bytes()
}

fn low(index: u64) -> u16 {
    u16::try_from(index & u64::from(u16::MAX)).unwrap_or_default()
}

fn is_same(tag: &[u8], other: &[u8]) -> bool {
    tag.ct_eq(other).into()
}

fn some<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..)?.first_chunk().copied()
}

#[cfg(test)]
mod tests;
