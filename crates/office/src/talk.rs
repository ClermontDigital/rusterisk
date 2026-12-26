//! The sound of a made-up phone: its SDP (RFC 4566, RFC 3264) and its packets (RFC 3550).
//!
//! Nobody listens, so a packet says who sent it and which one it is. That way a phone notices
//! everything that happened to it on the way.

use std::{
    collections::{BTreeMap, VecDeque},
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use crate::page::Seal;

/// 20 ms of G.711. A packet has one or more of these blocks.
const SAMPLES: u32 = 160;
pub const BLOCK: u32 = 20;
pub const EVERY: Duration = Duration::from_millis(BLOCK as u64);
const REPORT_EVERY: Duration = Duration::from_secs(5);
const MARK: &[u8; 4] = b"talk";
/// Two packets can be so much further apart, in samples, than they were sent. In a storm each of
/// them takes up to 40 ms.
const LATE: i64 = 40 * 8;
/// More packets of silence than there are between two sounds in any test.
const MOST_FILLED: u16 = 3000;
/// The mark, who has sent it, how many before it, and when.
const HEAD: usize = 14;
pub const ULAW: u8 = 0;
pub const ALAW: u8 = 8;
/// Keys that someone presses during a call (RFC 4733).
pub const KEYS: u8 = 101;
/// A key takes the place of so much sound, and its last packet comes three times.
const KEY_PACKETS: u32 = 5;
const WITH_REPEATS: u32 = KEY_PACKETS + 2;

/// What the other side wants: where to send, and as what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub to: SocketAddr,
    /// In the order of preference, and the one for keys behind all others.
    pub codecs: Vec<u8>,
    /// How many milliseconds it wants in a packet.
    pub length: u32,
    /// Only a page in a browser is told one, see `page.rs`.
    pub seal: Option<Seal>,
}

/// `codecs` can have `KEYS` as well.
pub fn describe(to: SocketAddr, codecs: &[u8], length: u32, version: u32) -> String {
    let (address, port) = (to.ip(), to.port());
    let list: String = codecs.iter().map(|codec| format!(" {codec}")).collect();
    format!(
        "v=0\r\no=- 7 {version} IN IP4 {address}\r\ns=-\r\nc=IN IP4 {address}\r\nt=0 0\r\n\
         m=audio {port} RTP/AVP{list}\r\n{}a=ptime:{length}\r\na=sendrecv\r\n",
        names(codecs)
    )
}

/// The lines that say what each number means.
pub fn names(codecs: &[u8]) -> String {
    let names = codecs.iter().map(|codec| match *codec {
        ULAW => "a=rtpmap:0 PCMU/8000\r\n".into(),
        ALAW => "a=rtpmap:8 PCMA/8000\r\n".into(),
        KEYS => "a=rtpmap:101 telephone-event/8000\r\na=fmtp:101 0-16\r\n".into(),
        other => format!("a=rtpmap:{other} other/8000\r\n"),
    });
    names.collect()
}

/// Reads what the system under test offers or answers to a desk phone, and is strict about it.
pub fn read(sdp: &str) -> Result<Wanted, String> {
    let wanted = read_as(sdp, "RTP/AVP")?;
    // Reports go to the port above.
    let port = wanted.to.port();
    match port.is_multiple_of(2) {
        true => Ok(wanted),
        false => Err(format!("the port {port} for sound")),
    }
}

/// The same for any kind of sound. `protocol` is what has to stand in `m=`.
pub fn read_as(sdp: &str, protocol: &str) -> Result<Wanted, String> {
    let mut kinds = String::new();
    let (mut host, mut media, mut length) = (None, None, BLOCK);
    for line in sdp
        .strip_suffix("\r\n")
        .ok_or("no end of line")?
        .split("\r\n")
    {
        let (kind, value) = line.split_once('=').ok_or(format!("the line {line:?}"))?;
        if value.is_empty() || line.contains(['\r', '\n']) {
            return Err(format!("the line {line:?}"));
        }
        kinds.push_str(kind);
        match kind {
            "c" => host = value.strip_prefix("IN IP4 ").map(str::to_owned),
            "m" => {
                if media.replace(value.to_owned()).is_some() {
                    return Err("more than one kind of sound".into());
                }
            }
            "a" if ["sendonly", "recvonly", "inactive"].contains(&value) => {
                return Err(format!("nobody asked for {value}"));
            }
            "a" => {
                if let Some(value) = value.strip_prefix("ptime:") {
                    // Phones here send whole blocks only.
                    let read = value.parse().ok().filter(|length: &u32| {
                        length.is_multiple_of(BLOCK) && (BLOCK..=60).contains(length)
                    });
                    length = read.ok_or(format!("packets of {value} ms"))?;
                }
            }
            _ => {}
        }
    }
    // The order is fixed (RFC 4566, 5). c= may stand before t= or after m=.
    let order = kinds.replace(['a', 'b'], "");
    if !["vosctm", "vostmc"].contains(&order.as_str()) {
        return Err(format!("the lines are in the order {kinds}"));
    }
    let host: IpAddr = host
        .ok_or("no address")?
        .parse()
        .map_err(|e| format!("the address: {e}"))?;
    let media = media.ok_or("no m=")?;
    let mut parts = media.split(' ');
    let (kind, port) = (parts.next(), parts.next());
    let port: u16 = port.and_then(|p| p.parse().ok()).ok_or("no port")?;
    if kind != Some("audio") || parts.next() != Some(protocol) || port == 0 {
        return Err(format!("m={media}"));
    }
    let numbers: Option<Vec<u8>> = parts.map(|n| n.parse().ok()).collect();
    let numbers = numbers.ok_or(format!("m={media}"))?;
    for number in &numbers {
        // Below 96 the number says it all, above it needs a name.
        let name = format!("a=rtpmap:{number} ");
        if *number >= 96 && !sdp.contains(&name) {
            return Err(format!("{number} has no name"));
        }
    }
    let mut codecs: Vec<u8> = numbers.iter().copied().filter(|n| *n < 96).collect();
    if codecs.is_empty() {
        return Err("no codec".into());
    }
    codecs.extend(numbers.contains(&KEYS).then_some(KEYS));
    let to = SocketAddr::new(host, port);
    Ok(Wanted {
        to,
        codecs,
        length,
        seal: None,
    })
}

/// What a phone sends during a call.
#[derive(Debug, Clone)]
pub struct Voice {
    /// Which phone this is.
    pub who: u16,
    pub to: SocketAddr,
    pub codec: u8,
    /// How many milliseconds it sends in a packet.
    pub length: u32,
    source: u32,
    sequence: u16,
    timestamp: u32,
    /// How many packets it has sent, and how many blocks there would be if it had never been silent.
    /// The sequence number counts the first, and the time goes on with the second (RFC 3550, 5.1).
    sent: u32,
    passed: u32,
    next: Duration,
    next_report: Duration,
    /// What was pressed, and what is being sent of that.
    keys: VecDeque<u8>,
    key: Option<Key>,
}

/// It has the time when it was pressed in all of its packets.
#[derive(Debug, Clone, Copy)]
struct Key {
    key: u8,
    /// What was `sent` and what had `passed` before it.
    sent: u32,
    passed: u32,
}

impl Voice {
    pub fn new(now: Duration, who: u16, wanted: &Wanted, codec: u8, random: [u8; 10]) -> Self {
        let [a, b, c, d, e, f, g, h, i, j] = random;
        Self {
            who,
            to: wanted.to,
            codec,
            length: wanted.length,
            source: u32::from_be_bytes([a, b, c, d]),
            timestamp: u32::from_be_bytes([e, f, g, h]),
            sequence: u16::from_be_bytes([i, j]),
            sent: 0,
            passed: 0,
            next: now,
            next_report: now + REPORT_EVERY,
            keys: VecDeque::new(),
            key: None,
        }
    }

    /// By its number in RFC 4733: 0 to 9, 10 for the star, and 11 for the hash.
    pub fn press(&mut self, key: u8) {
        self.keys.push_back(key);
    }

    pub fn next_due(&self) -> Duration {
        self.next.min(self.next_report)
    }

    /// How many blocks a packet has.
    fn blocks(&self) -> u32 {
        self.length / BLOCK
    }

    pub fn stop(&mut self) {
        (self.next, self.next_report) = (Duration::MAX, Duration::MAX);
    }

    /// The packet, and whether it is a report, which goes to the port above. A phone that
    /// `is_silent` sends only those.
    pub fn due(&mut self, now: Duration, is_silent: bool) -> Option<(Vec<u8>, bool)> {
        if now >= self.next {
            self.next += EVERY * self.blocks();
            let packet = (!is_silent).then(|| self.packet());
            self.sent += u32::from(!is_silent);
            self.passed += self.blocks();
            return Some((packet?, false));
        }
        if now >= self.next_report {
            self.next_report += REPORT_EVERY;
            return Some((self.report(), true));
        }
        None
    }

    fn packet(&mut self) -> Vec<u8> {
        let (sent, passed) = (self.sent, self.passed);
        if self.key.is_none_or(|key| sent >= key.sent + WITH_REPEATS) {
            let next = self.keys.pop_front();
            self.key = next.map(|key| Key { key, sent, passed });
        }
        let (kind, time, content) = match self.key {
            Some(it) => (KEYS, it.passed, key_packet(it.key, sent - it.sent)),
            None => {
                let block = |n| payload(self.codec, self.who, sent, passed + n);
                let content = (0..self.blocks()).flat_map(block).collect();
                (self.codec, passed, content)
            }
        };
        let mut packet = vec![0x80, kind];
        let sequence = self.sequence.wrapping_add((sent & 0xffff) as u16);
        packet.extend(sequence.to_be_bytes());
        let timestamp = self.timestamp.wrapping_add(time.wrapping_mul(SAMPLES));
        packet.extend(timestamp.to_be_bytes());
        packet.extend(self.source.to_be_bytes());
        packet.extend(content);
        packet
    }

    /// A sender report without blocks, and a name.
    fn report(&self) -> Vec<u8> {
        let mut packet = vec![0x80, 200, 0, 6];
        packet.extend(self.source.to_be_bytes());
        packet.extend([0; 8]);
        let timestamp = self
            .timestamp
            .wrapping_add(self.passed.wrapping_mul(SAMPLES));
        packet.extend(timestamp.to_be_bytes());
        packet.extend(self.sent.to_be_bytes());
        packet.extend((self.sent * SAMPLES).to_be_bytes());
        packet.extend([0x81, 202, 0, 3]);
        packet.extend(self.source.to_be_bytes());
        packet.extend([1, 5, b'p', b'h', b'o', b'n', b'e', 0]);
        packet
    }
}

/// RFC 4733, 2.3: the key, whether it is over, how loud it is, and how long it has been pressed.
fn key_packet(key: u8, number: u32) -> Vec<u8> {
    let packets = (number + 1).min(KEY_PACKETS);
    let is_over = u8::from(packets == KEY_PACKETS);
    let [.., d1, d2] = (packets * SAMPLES).to_be_bytes();
    vec![key, is_over << 7 | 10, d1, d2]
}

/// Four bits as a sample. These 16 steps have the same number in both kinds of G.711 (tables 3 and
/// 4), so nothing of them gets lost if the other side exchanges one kind for the other.
fn sample(codec: u8, bits: u8) -> u8 {
    match codec {
        ULAW => (64 + bits) ^ 0x7f,
        _ => (63 + bits) ^ 0x55,
    }
}

fn bits(codec: u8, sound: u8) -> Option<u8> {
    (0..16).find(|bits| sample(codec, *bits) == sound)
}

fn payload(codec: u8, who: u16, sent: u32, passed: u32) -> Vec<u8> {
    let mut content = MARK.to_vec();
    content.extend(who.to_be_bytes());
    content.extend(sent.to_be_bytes());
    content.extend(passed.to_be_bytes());
    let next = |filling: u8, byte: &u8| filling.wrapping_mul(5).wrapping_add(*byte);
    let mut filling = content.iter().fold(1, next);
    while content.len() < SAMPLES as usize / 2 {
        content.push(filling);
        filling = next(filling, &1);
    }
    let halves = content.iter().flat_map(|byte| [byte >> 4, byte & 15]);
    halves.map(|bits| sample(codec, bits)).collect()
}

/// Who has sent this packet, how many before it, when, and how many blocks it has.
fn read_packet(codec: u8, sound: &[u8]) -> Option<(u16, u32, u32, u32)> {
    let (who, sent, passed) = read_payload(codec, sound.get(..SAMPLES as usize)?)?;
    let mut blocks = 0;
    for block in sound.chunks(SAMPLES as usize) {
        if block != payload(codec, who, sent, passed + blocks) {
            return None;
        }
        blocks += 1;
    }
    Some((who, sent, passed, blocks))
}

/// The same of its first block.
fn read_payload(codec: u8, sound: &[u8]) -> Option<(u16, u32, u32)> {
    let (pairs, _) = sound.as_chunks::<2>();
    let bytes = pairs.iter().take(HEAD).map(|[high, low]| {
        let (high, low) = (bits(codec, *high)?, bits(codec, *low)?);
        Some(high << 4 | low)
    });
    let bytes: Vec<u8> = bytes.collect::<Option<_>>()?;
    let [_, _, _, _, w1, w2, n1, n2, n3, n4, p1, p2, p3, p4] = *bytes.first_chunk()?;
    let who = u16::from_be_bytes([w1, w2]);
    let [sent, passed] = [[n1, n2, n3, n4], [p1, p2, p3, p4]].map(u32::from_be_bytes);
    (sound == payload(codec, who, sent, passed)).then_some((who, sent, passed))
}

/// Who has said this, which is in A-law, how many blocks were there before it, and how many it has.
pub fn said_in(sound: &[u8]) -> Option<(u16, u32, u32)> {
    let (who, _, passed, blocks) = read_packet(ALAW, sound)?;
    Some((who, passed, blocks))
}

/// Whether somebody has said what is in this packet. Otherwise the engine plays something.
pub fn is_said(packet: &[u8]) -> bool {
    packet.get(12..).is_some_and(is_of_a_phone)
}

/// The same for one that can have a key in it as well.
pub fn is_played(packet: &[u8]) -> bool {
    let is_key = packet.get(1).is_some_and(|kind| kind & 0x7f == KEYS);
    !is_key && !is_said(packet)
}

/// Whether nothing at all can be heard in it, in either kind of G.711.
pub fn is_silence(packet: &[u8]) -> bool {
    let sound = packet.get(12..).unwrap_or_default();
    let is_all = |silent: u8| sound.iter().all(|byte| *byte == silent);
    sound.len() >= SAMPLES as usize && (is_all(0xd5) || is_all(0xff))
}

/// Whether a phone has said this, in either kind of G.711.
fn is_of_a_phone(sound: &[u8]) -> bool {
    [ULAW, ALAW].into_iter().any(|codec| {
        let said = payload(codec, 0, 0, 0);
        let mut mark = sound.iter().zip(&said).take(2 * MARK.len());
        mark.all(|(heard, said)| heard == said)
    })
}

/// What a phone heard of one other phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heard {
    /// How many blocks of sound. As long as nobody wants longer packets, each has one.
    pub packets: u32,
    /// How many milliseconds the last packet had.
    pub length: u32,
    /// How many the sender had sent before the first one that arrived.
    pub missed_at_first: u32,
    pub first: Duration,
    pub last: Duration,
    /// Each key once, and when it was pressed, in packets of sound since the call began.
    pub keys: Vec<(u8, u32)>,
    /// How far the time of the sender was ahead of its packets after the last one, because it was
    /// silent or its packets were longer.
    left_out: u32,
    /// Source, and how far sequence number and timestamp are from what the sender counted. They
    /// stay the same for the whole call.
    source: u32,
    sequence: u16,
    timestamp: u32,
}

/// What a phone heard of the engine itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recording {
    /// How many blocks of sound, as in `Heard`.
    pub packets: u32,
    /// How many milliseconds the last packet had.
    pub length: u32,
    /// Somebody was heard since then, and the numbers have gone on with that.
    is_over: bool,
    source: u32,
    /// The first one that came.
    sequence: u16,
    timestamp: u32,
    at: Duration,
}

#[derive(Debug, Clone, Default)]
pub struct Ear {
    pub heard: BTreeMap<u16, Heard>,
    pub recording: Option<Recording>,
    /// At the other end of a line. The engine puts silence there wherever nothing comes, because
    /// some providers end a call that says nothing. It is a part of the same stream, so the numbers
    /// of whoever talks go on behind it.
    pub is_filled: bool,
    /// The engine has played something for it, also if nothing of that has come.
    pub is_played_to: bool,
    /// How many packets of silence came, and from which source all of them did.
    pub silent: u32,
    source: Option<u32>,
}

impl Ear {
    pub fn new(is_filled: bool) -> Self {
        Self {
            is_filled,
            ..Self::default()
        }
    }

    pub fn packet(&mut self, now: Duration, codec: u8, packet: &[u8]) -> Result<(), String> {
        let (sequence, timestamp, source, sound) = parts(codec, packet)?;
        let content = read_packet(codec, sound);
        let (who, sent, passed, blocks) = content.ok_or("the sound was changed on the way")?;
        let sequence = sequence.wrapping_sub((sent & 0xffff) as u16);
        let timestamp = timestamp.wrapping_sub(passed.wrapping_mul(SAMPLES));
        let heard = self.heard.entry(who).or_insert(Heard {
            packets: 0,
            length: 0,
            missed_at_first: sent,
            first: now,
            last: now,
            keys: Vec::new(),
            left_out: 0,
            source,
            sequence,
            timestamp,
        });
        heard.packets += blocks;
        heard.length = blocks * BLOCK;
        heard.last = now;
        heard.left_out = (passed + blocks).saturating_sub(sent + 1);
        // Where the engine plays something in between, its packets are counted as well.
        let is_filled = self.is_filled || self.is_played_to;
        if let Some(recording) = &mut self.recording {
            recording.is_over = true;
        }
        let is_same = heard.source == source;
        let ahead = sequence.wrapping_sub(heard.sequence).cast_signed();
        if is_same && (heard.sequence, heard.timestamp) == (sequence, timestamp) {
            Ok(())
        } else if is_filled && is_same && ahead.unsigned_abs() < MOST_FILLED {
            (heard.sequence, heard.timestamp) = (sequence, timestamp);
            Ok(())
        } else {
            Err("source, number or time of the sound jumped".into())
        }
    }

    /// A packet of silence, see `is_filled`.
    pub fn silence(&mut self, codec: u8, packet: &[u8]) -> Result<(), String> {
        let (_, _, source, _) = parts(codec, packet)?;
        self.silent += 1;
        let known = *self.source.get_or_insert(source);
        let is_of_the_stream = self.heard.values().all(|heard| heard.source == source);
        if known == source && is_of_the_stream {
            Ok(())
        } else {
            Err("silence from another source than the sound".into())
        }
    }

    /// Something that the engine plays, such as music. What it is, `crates/sound` tests. Here it has
    /// to be one stream that goes on with the time, also after the phone was on hold. If somebody
    /// was heard in between, it is still from the same source.
    pub fn recording(&mut self, now: Duration, codec: u8, packet: &[u8]) -> Result<(), String> {
        let (sequence, timestamp, source, sound) = parts(codec, packet)?;
        let is_whole = !sound.is_empty() && sound.len().is_multiple_of(SAMPLES as usize);
        if !is_whole || is_of_a_phone(sound) {
            return Err("nothing that the engine plays".into());
        }
        self.is_played_to = true;
        if self.heard.values().any(|heard| heard.source != source) {
            return Err("what the engine plays has another source than the sound".into());
        }
        let new = Recording {
            packets: 0,
            length: 0,
            is_over: false,
            source,
            sequence,
            timestamp,
            at: now,
        };
        let heard = self.recording.get_or_insert(new.clone());
        if heard.is_over && heard.source == source {
            let packets = heard.packets;
            *heard = Recording { packets, ..new };
        }
        let blocks = sound.len() as u32 / SAMPLES;
        heard.packets += blocks;
        heard.length = blocks * BLOCK;
        // Either can be below zero, because packets overtake each other.
        let number = i64::from(sequence.wrapping_sub(heard.sequence).cast_signed());
        let ticks = i64::from(timestamp.wrapping_sub(heard.timestamp).cast_signed());
        let passed = (now - heard.at).as_millis() as i64 * 8;
        let is_in_time = (ticks - passed).abs() <= LATE;
        let is_in_order = ticks.abs() >= number.abs() * i64::from(SAMPLES);
        if heard.source == source && is_in_time && is_in_order {
            Ok(())
        } else {
            Err("source, number or time of what the engine plays jumped".into())
        }
    }

    /// A packet that says that a key is pressed. It has to fit to the sound around it.
    pub fn key(&mut self, packet: &[u8]) -> Result<(), String> {
        let [_, _, s1, s2, t1, t2, t3, t4, a, b, c, d, ref content @ ..] = *packet else {
            return Err("shorter than a header".into());
        };
        let source = u32::from_be_bytes([a, b, c, d]);
        let mut others = self.heard.values_mut();
        let heard = others.find(|heard| heard.source == source);
        let heard = heard.ok_or("a key of someone who has not said anything")?;
        let number = u16::from_be_bytes([s1, s2]).wrapping_sub(heard.sequence);
        let time = u32::from_be_bytes([t1, t2, t3, t4]).wrapping_sub(heard.timestamp);
        let start = time / SAMPLES;
        let key = content.first().copied().unwrap_or_default();
        let sent_before = start.checked_sub(heard.left_out);
        let number = sent_before.and_then(|before| u32::from(number).checked_sub(before));
        let is_right = number.is_some_and(|number| {
            number < WITH_REPEATS && key < 16 && *content == key_packet(key, number)
        });
        if !is_right || !time.is_multiple_of(SAMPLES) {
            return Err("a key was changed on the way".into());
        }
        match heard.keys.iter().find(|(_, at)| *at == start) {
            None => heard.keys.push((key, start)),
            Some((known, _)) if *known == key => {}
            Some((known, _)) => return Err(format!("the key {known} became {key}")),
        }
        Ok(())
    }
}

/// Sequence number, timestamp, source, and the sound.
fn parts(codec: u8, packet: &[u8]) -> Result<(u16, u32, u32, &[u8]), String> {
    let (head, sound) = packet.split_at_checked(12).ok_or("shorter than a header")?;
    let [first, kind, s1, s2, t1, t2, t3, t4, a, b, c, d] = *head else {
        return Err("no header".into());
    };
    if first != 0x80 {
        return Err(format!("begins with {first:#x}"));
    }
    if kind & 0x7f != codec {
        return Err(format!("codec {}, agreed was {codec}", kind & 0x7f));
    }
    let timestamp = u32::from_be_bytes([t1, t2, t3, t4]);
    let source = u32::from_be_bytes([a, b, c, d]);
    Ok((u16::from_be_bytes([s1, s2]), timestamp, source, sound))
}

/// A report has to be one from top to bottom (RFC 3550, 6.4).
pub fn check_report(packet: &[u8]) -> Result<(), String> {
    let mut rest = packet;
    let mut is_first = true;
    while !rest.is_empty() {
        let [first, kind, l1, l2, ..] = *rest else {
            return Err("cut off".into());
        };
        let length = 4 * (usize::from(u16::from_be_bytes([l1, l2])) + 1);
        let is_right = first >> 6 == 2 && (200..=204).contains(&kind);
        // The first one says what was sent or received.
        if !is_right || is_first && !(200..=201).contains(&kind) {
            return Err(format!("begins with {first:#x} {kind}"));
        }
        rest = rest.get(length..).ok_or("shorter than it says")?;
        is_first = false;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptions() {
        let address: IpAddr = "192.168.1.2".parse().unwrap();
        let to = SocketAddr::new(address, 10000);
        for codecs in [&[8, 0, KEYS][..], &[8, 0], &[0]] {
            for length in [20, 40] {
                let wanted = read(&describe(to, codecs, length, 1)).unwrap();
                let (codecs, seal) = (codecs.to_vec(), None);
                let expected = Wanted {
                    to,
                    codecs,
                    length,
                    seal,
                };
                assert_eq!(wanted, expected);
            }
        }
        let good = describe(to, &[8, 0, KEYS], 20, 1);
        for (from, to) in [
            ("m=audio 10000", "m=audio 10001"),
            ("m=audio 10000", "m=audio 0"),
            ("RTP/AVP 8 0 101", "RTP/AVP 101"),
            ("a=rtpmap:101 telephone-event/8000\r\n", ""),
            ("a=sendrecv", "a=sendonly"),
            ("a=ptime:20", "a=ptime:30"),
            ("c=IN IP4 192.168.1.2\r\n", ""),
            ("s=-\r\n", ""),
            ("t=0 0\r\n", "t=0 0\nx=1\r\n"),
        ] {
            let wrong = good.replacen(from, to, 1);
            assert_ne!(wrong, good, "{from}");
            assert!(read(&wrong).is_err(), "{from} became {to}");
        }
    }

    /// More than two packets can be apart.
    const LATER: Duration = Duration::from_millis(50);

    fn voice() -> Voice {
        let wanted = Wanted {
            to: "192.168.1.2:10000".parse().unwrap(),
            codecs: vec![ALAW],
            length: 20,
            seal: None,
        };
        Voice::new(Duration::ZERO, 7, &wanted, ALAW, [0xff; 10])
    }

    #[test]
    fn an_ear_notices_what_happened_on_the_way() {
        let (mut voice, mut ear) = (voice(), Ear::default());
        let mut packets = Vec::new();
        for n in 0..300 {
            let (packet, is_report) = voice.due(EVERY * n, false).unwrap();
            if is_report {
                check_report(&packet).unwrap();
            } else {
                packets.push(packet);
            }
        }
        // Lost, doubled and swapped ones are the network's fault.
        packets.remove(5);
        packets.swap(8, 9);
        packets.push(packets[3].clone());
        for packet in &packets {
            assert_eq!(ear.packet(EVERY, ALAW, packet), Ok(()));
        }
        assert_eq!(ear.heard[&7].packets as usize, packets.len());
        for place in [0, 1, 3, 7, 11, 13, 20, 171] {
            let mut wrong = packets[20].clone();
            wrong[place] ^= 1;
            assert!(ear.packet(EVERY, ALAW, &wrong).is_err(), "byte {place}");
        }
        assert!(ear.packet(EVERY, ULAW, &packets[20]).is_err());
        assert!(ear.packet(EVERY, ALAW, &packets[20][..171]).is_err());
    }

    /// Packets get lost, come twice or overtake each other. While a phone is on hold there are none,
    /// and the time goes on.
    #[test]
    fn what_the_engine_plays_is_one_stream() {
        let packet = |number: u16, time: u32| {
            let mut packet = vec![0x80, ALAW];
            packet.extend(0xfff0_u16.wrapping_add(number).to_be_bytes());
            packet.extend(0xffff_ff00_u32.wrapping_add(time * SAMPLES).to_be_bytes());
            packet.extend([1, 2, 3, 4]);
            packet.extend([0xd5; SAMPLES as usize]);
            packet
        };
        let mut ear = Ear::default();
        let good = [(0, 0), (1, 1), (3, 3), (2, 2), (2, 2), (4, 100), (6, 102)];
        for (number, time) in good {
            let heard = ear.recording(EVERY * time, ALAW, &packet(number, time));
            assert_eq!(heard, Ok(()), "{number}");
        }
        assert_eq!(ear.recording.as_ref().unwrap().packets, 7);

        let (now, good) = (EVERY * 103, packet(7, 103));
        for place in [0, 1, 2, 4, 5, 8, 11] {
            let mut wrong = good.clone();
            wrong[place] ^= 1;
            assert!(ear.recording(now, ALAW, &wrong).is_err(), "byte {place}");
        }
        assert!(ear.recording(now + LATER, ALAW, &good).is_err());
        assert!(ear.recording(now, ULAW, &good).is_err());
        assert!(ear.recording(now, ALAW, &good[..171]).is_err());
        // Another phone cannot be heard there, whichever kind its sound comes in.
        for codec in [ALAW, ULAW] {
            let mut of_a_phone = good.clone();
            of_a_phone.truncate(12);
            of_a_phone.extend(payload(codec, 7, 0, 0));
            let why = ear.recording(now, ALAW, &of_a_phone).unwrap_err();
            assert_eq!(why, "nothing that the engine plays");
        }
    }

    /// On hold somebody hears music. All of it is one stream, whose numbers go on.
    #[test]
    fn music_in_the_middle_of_a_call() {
        let (mut voice, mut ear) = (voice(), Ear::default());
        let (mut now, mut music) = (Duration::ZERO, 0_u16);
        for turn in 1..=3 {
            for _ in 0..50 {
                let (mut packet, _) = voice.due(now, false).unwrap();
                now = voice.next;
                let number = u16::from_be_bytes([packet[2], packet[3]]).wrapping_add(music);
                packet[2..4].copy_from_slice(&number.to_be_bytes());
                assert_eq!(ear.packet(now, ALAW, &packet), Ok(()));
                // What comes next has the next number, and is of the same length.
                let time = u32::from_be_bytes(*packet[4..].first_chunk().unwrap());
                let mut next = packet.clone();
                next[2..4].copy_from_slice(&number.wrapping_add(1).to_be_bytes());
                next[4..8].copy_from_slice(&time.wrapping_add(SAMPLES).to_be_bytes());
                next[12..].fill(0x35);
                if voice.sent % 50 == 0 {
                    music += 1;
                    assert_eq!(ear.recording(now + EVERY, ALAW, &next), Ok(()));
                    next[8] ^= 1;
                    assert!(ear.recording(now + EVERY, ALAW, &next).is_err());
                }
            }
            assert_eq!(ear.recording.as_ref().unwrap().packets, turn);
            assert_eq!(ear.recording.as_ref().unwrap().length, BLOCK);
        }
        assert_eq!(ear.heard[&7].packets, 150);
    }

    /// The time goes on as before, and so do the numbers.
    #[test]
    fn packets_can_get_longer() {
        let (mut voice, mut ear) = (voice(), Ear::default());
        let (mut now, mut packets) = (Duration::ZERO, Vec::new());
        for length in [20, 40, 20, 60] {
            voice.length = length;
            for n in 0..50 {
                if n == 10 {
                    voice.press(5);
                }
                // The next one is always due before a report.
                let (packet, _) = voice.due(now, false).unwrap();
                now = voice.next;
                if packet[1] == KEYS {
                    assert_eq!(ear.key(&packet), Ok(()), "{length}");
                } else {
                    assert_eq!(ear.packet(now, ALAW, &packet), Ok(()), "{length}");
                    assert_eq!(ear.heard[&7].length, length);
                    packets.push(packet);
                }
            }
        }
        // 43 packets of each length, and one key.
        assert_eq!(ear.heard[&7].packets, 43 * (1 + 2 + 1 + 3));
        assert_eq!(ear.heard[&7].keys.len(), 4);
        let long = packets.pop().unwrap();
        assert_eq!(long.len(), 12 + 3 * SAMPLES as usize);
        for place in [12, 172, 332, 491] {
            let mut wrong = long.clone();
            wrong[place] ^= 1;
            assert!(ear.packet(now, ALAW, &wrong).is_err(), "byte {place}");
        }
        assert!(ear.packet(now, ALAW, &long[..400]).is_err());
    }

    /// The other side may exchange the two kinds of G.711, but then the sound has to be the same.
    #[test]
    fn an_ear_understands_both_kinds_of_g711() {
        let (mut voice, mut ear) = (voice(), Ear::default());
        for n in 0..20 {
            let (packet, _) = voice.due(EVERY * n, false).unwrap();
            assert_eq!(ear.packet(EVERY, ALAW, &packet), Ok(()));
            let mut other = packet.clone();
            other[1] = ULAW;
            assert!(ear.packet(EVERY, ULAW, &other).is_err(), "only the number");
            for sound in &mut other[12..] {
                *sound = sample(ULAW, bits(ALAW, *sound).unwrap());
            }
            assert_eq!(ear.packet(EVERY, ULAW, &other), Ok(()));
        }
        assert_eq!(ear.heard[&7].packets, 40);
    }

    #[test]
    fn keys_between_the_sound() {
        let (mut voice, mut ear) = (voice(), Ear::default());
        let mut packets = Vec::new();
        for n in 0..100 {
            if n == 50 {
                voice.press(5);
                voice.press(11);
            }
            packets.push(voice.due(EVERY * n, false).unwrap().0);
        }
        let is_key = |packet: &&Vec<u8>| packet[1] == KEYS;
        assert_eq!(packets.iter().filter(is_key).count(), 14);
        assert!(ear.key(&packets[50]).is_err(), "nobody has said anything");
        for (n, packet) in packets.iter().enumerate() {
            let heard = if (50..64).contains(&n) {
                ear.key(packet)
            } else {
                ear.packet(EVERY, ALAW, packet)
            };
            assert_eq!(heard, Ok(()), "{n}");
        }
        assert_eq!(ear.heard[&7].keys, [(5, 50), (11, 57)]);
        assert_eq!(ear.heard[&7].packets, 86);
        for place in [3, 7, 11, 12, 13, 14, 15] {
            let mut wrong = packets[52].clone();
            wrong[place] ^= 1;
            assert!(ear.key(&wrong).is_err(), "byte {place}");
        }
        assert!(ear.key(&packets[52][..15]).is_err());
    }

    /// On hold for more than a minute. That is more than the 3,000 packets after which a receiver
    /// may take it for the sound of someone else (RFC 3550, A.1).
    #[test]
    fn a_silent_phone_leaves_nothing_out() {
        let (mut voice, mut ear) = (voice(), Ear::default());
        let mut numbers = Vec::new();
        for n in 0..4000 {
            let is_silent = (10..3990).contains(&n);
            if n == 3995 {
                voice.press(5);
            }
            let packet = match voice.due(EVERY * n, is_silent) {
                Some((packet, false)) if packet[1] == KEYS => {
                    assert_eq!(ear.key(&packet), Ok(()));
                    packet
                }
                Some((packet, false)) => {
                    assert_eq!(ear.packet(EVERY * n, ALAW, &packet), Ok(()));
                    packet
                }
                _ => continue,
            };
            numbers.push(u16::from_be_bytes([packet[2], packet[3]]));
        }
        assert_eq!(numbers.len(), 20);
        let is_next = |pair: &[u16]| pair[1] == pair[0].wrapping_add(1);
        assert!(numbers.windows(2).all(is_next), "{numbers:?}");
        assert_eq!(ear.heard[&7].keys, [(5, 3995)]);
    }

    #[test]
    fn reports() {
        let report = voice().report();
        assert_eq!(check_report(&report), Ok(()));
        assert!(check_report(&report[..report.len() - 4]).is_err());
        assert!(check_report(&report[28..]).is_err());
        assert!(check_report(&[0; 8]).is_err());
    }
}
