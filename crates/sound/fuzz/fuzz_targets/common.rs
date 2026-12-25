//! What phones say, and what has to be true for all that they hear.
//!
//! Chance alone would hardly ever make a description or a stream of sound. So most of them begin as
//! good ones, and some are then spoilt.

use libfuzzer_sys::arbitrary::{Result, Unstructured};
use types::limits::SOUND_PACKET_BYTES;

const FORMATS: &[&str] = &[
    "8 0 101", "8", "0 8", "0 101", "98 97", "101 8 0", "8 8 0 0", "18",
];

/// They can stand anywhere, also where they mean nothing.
const LINES: &[&str] = &[
    "a=rtpmap:97 telephone-event/8000",
    "a=rtpmap:98 PCMA/8000/1",
    "a=rtpmap:0 pcma/8000",
    "a=rtpmap:8 opus/48000/2",
    "a=rtpmap:200 PCMU/8000",
    "a=ptime:30",
    "a=ptime:0",
    "a=maxptime:10",
    "a=rtcp:7001",
    "a=rtcp:0",
    "a=sendrecv",
    "a=sendonly",
    "a=recvonly",
    "a=inactive",
    "c=IN IP4 0.0.0.0",
    "c=IN IP4 127.0.0.1",
    "c=IN IP4 203.0.113.9",
    "c=IN IP4 192.168.1.30/127",
    "c=IN IP6 fd00::50",
    "c=IN IP4 phone.example",
    "c= IN  IP4 192.168.1.40",
    "m=audio 0 RTP/AVP 8",
    "m=audio 7000/2 rtp/avpf 0 8",
    "m=audio 5004 RTP/SAVP 8",
    "m=video 5006 RTP/AVP 31 32",
    "m=image 5008 udptl t38",
    "m=x 1 y",
    "",
];

/// So many streams that our answer gets too long, though the offer is not.
const MANY: usize = 1700;

/// What a phone says about its sound.
pub fn description(input: &mut Unstructured<'_>, address: &str, port: u16) -> Result<String> {
    let mut lines = vec!["v=0".to_owned(), format!("c=IN IP4 {address}")];
    add_lines(input, &mut lines)?;
    let formats = input.choose(FORMATS)?;
    lines.push(format!("m=audio {port} RTP/AVP {formats}"));
    lines.push("a=rtpmap:101 telephone-event/8000".to_owned());
    add_lines(input, &mut lines)?;
    if input.int_in_range(0..=499u16)? == 499 {
        lines.extend(vec!["m=x 1 y".to_owned(); MANY]);
    }
    let end = match input.int_in_range(0..=9u8)? {
        9 => "\n",
        _ => "\r\n",
    };
    let mut text = (lines.join(end) + end).into_bytes();
    if input.int_in_range(0..=7u8)? == 7 {
        spoil(&mut text, input)?;
    }
    Ok(String::from_utf8_lossy(&text).into_owned())
}

fn add_lines(input: &mut Unstructured<'_>, lines: &mut Vec<String>) -> Result<()> {
    for _ in 0..input.int_in_range(0..=3u8)? {
        lines.push((*input.choose(LINES)?).to_owned());
    }
    Ok(())
}

/// Puts other bytes in the place of a few.
fn spoil(message: &mut Vec<u8>, input: &mut Unstructured<'_>) -> Result<()> {
    for _ in 0..input.int_in_range(1..=3u8)? {
        let start = input.int_in_range(0..=message.len())?;
        let end = start + input.int_in_range(0..=8usize)?;
        let end = end.min(message.len());
        let bytes = some_bytes(input, 40)?;
        drop(message.splice(start..end, bytes.iter().copied()));
    }
    Ok(())
}

pub fn some_bytes<'a>(input: &mut Unstructured<'a>, most: usize) -> Result<&'a [u8]> {
    let length = input.int_in_range(0..=most)?;
    let left = input.len();
    input.bytes(length.min(left))
}

/// One phone that talks.
#[derive(Debug, Clone, Copy)]
pub struct Speaker {
    source: u32,
    sequence: u16,
    timestamp: u32,
}

impl Speaker {
    pub fn new(source: u32) -> Self {
        Self {
            source,
            sequence: 0,
            timestamp: 0,
        }
    }

    /// The next one, as it should be.
    pub fn next_packet(&mut self) -> Vec<u8> {
        self.sequence = self.sequence.wrapping_add(1);
        self.timestamp = self.timestamp.wrapping_add(160);
        self.packet(0x80, 8, 160)
    }

    /// One that may be lost, late, there twice, too long, or from a phone that has begun again.
    pub fn any_packet(&mut self, input: &mut Unstructured<'_>) -> Result<Vec<u8>> {
        // As many as 65,535 further is one back.
        let numbers = [1, 1, 1, 1, 1, 2, 0, 65_535, 65_440, 2_999, 3_001, 40_000];
        let ticks = [160, 160, 160, 160, 0, 80, 41_000, 1 << 31, u32::MAX - 159];
        let kinds = [8, 8, 0, 101, 98, 97, 0x80 | 8, 13, 72, 200];
        let flags = [0x80, 0x80, 0x80, 0x80, 0x82, 0x90, 0xa0, 0xbf, 0x40];
        let lengths = [160, 160, 0, 4, 1_487, 1_488, 1_489, 1_500, 2_000];
        self.sequence = self.sequence.wrapping_add(*input.choose(&numbers)?);
        self.timestamp = self.timestamp.wrapping_add(*input.choose(&ticks)?);
        if input.int_in_range(0..=15u8)? == 15 {
            self.source ^= 1;
        }
        let (flags, kind) = (*input.choose(&flags)?, *input.choose(&kinds)?);
        let mut packet = self.packet(flags, kind, *input.choose(&lengths)?);
        let start = 12 + 4 * usize::from(flags & 0x0f);
        if flags & 0x10 != 0
            && let Some(extension) = packet.get_mut(start..start + 4)
        {
            extension.copy_from_slice(&[0, 0, 0, *input.choose(&[1, 0, 2, 255])?]);
        }
        if flags & 0x20 != 0
            && let Some(padding) = packet.last_mut()
        {
            *padding = *input.choose(&[4, 0, 1, 255])?;
        }
        Ok(packet)
    }

    fn packet(&self, flags: u8, kind: u8, length: usize) -> Vec<u8> {
        let mut packet = vec![flags, kind];
        packet.extend(self.sequence.to_be_bytes());
        packet.extend(self.timestamp.to_be_bytes());
        packet.extend(self.source.to_be_bytes());
        // Other sound in each packet, so that it cannot be mistaken for that of another one.
        let first = usize::from(self.sequence);
        packet.extend((first..first + length).map(|n| n as u8));
        packet
    }
}

/// A report about what a phone has sent or heard, which can say anything.
pub fn report(input: &mut Unstructured<'_>, source: u32) -> Result<Vec<u8>> {
    let (kind, words) = *input.choose(&[(200, 6), (200, 6), (201, 1), (200, 7), (203, 1)])?;
    let mut report = vec![0x80, kind, 0, words];
    report.extend(source.to_be_bytes());
    report.extend(some_bytes(input, 40)?);
    if input.int_in_range(0..=7u8)? != 7 {
        report.resize(4 + 4 * usize::from(words), 0);
    }
    Ok(report)
}

/// What one phone hears. For the phone it is one stream, and it comes from us, whoever talks.
#[derive(Debug, Default)]
pub struct Stream {
    /// What we are called in it.
    source: Option<u32>,
    /// Who talks. `None` if somebody else does from here on.
    speaker: Option<u32>,
    /// The highest numbers up to now: that of the speaker, and ours.
    highest: Option<(u16, u16)>,
    /// Those of ours that are not far behind the highest one.
    used: Vec<u16>,
}

impl Stream {
    /// One in which we have this name. Otherwise the first packet says it.
    pub fn from_us(source: u32) -> Self {
        Self {
            source: Some(source),
            ..Self::default()
        }
    }

    pub fn another_speaker(&mut self) {
        self.speaker = None;
    }

    /// `said` came from the speaker, and `heard` is what we made of it.
    pub fn check(&mut self, said: &[u8], heard: &[u8]) {
        assert!(heard.len() <= said.len(), "it got longer");
        assert!(heard.len() <= SOUND_PACKET_BYTES, "it is too long");
        assert_eq!(heard[0], 0x80, "only the plain header is ours");
        self.is_ours(heard, 8);
        let padding = match said[0] & 0x20 {
            0 => 0,
            _ => usize::from(said[said.len() - 1]),
        };
        let all = &said[..said.len() - padding];
        assert!(ends_with(all, &heard[12..]), "it is other sound");

        let (theirs, ours) = (number(said), number(heard));
        assert!(!self.used.contains(&ours), "the number {ours} came twice");
        let speaker = Some(word(said, 8));
        if let Some((their_highest, our_highest)) = self.highest {
            let further = ours.wrapping_sub(our_highest).cast_signed();
            let should = theirs.wrapping_sub(their_highest).cast_signed();
            let goes_on = self.speaker == speaker && further == should;
            assert!(goes_on || further == 1, "a gap of {further} is our own");
            if goes_on && further < 0 {
                // It is late, and has the place that was free for it.
                self.used.push(ours);
                return;
            }
        }
        self.speaker = speaker;
        self.highest = Some((theirs, ours));
        self.used.push(ours);
        self.used.retain(|used| ours.wrapping_sub(*used) < 200);
    }

    /// The same for a packet of a clip, which nobody has said.
    pub fn check_clip(&mut self, heard: &[u8]) {
        assert!(heard.len() <= SOUND_PACKET_BYTES, "it is too long");
        assert_eq!(heard[0], 0x80, "only the plain header is ours");
        self.is_ours(heard, 8);
        let ours = number(heard);
        if let Some((_, highest)) = self.highest {
            assert_eq!(ours, highest.wrapping_add(1), "a clip has a gap");
        }
        self.speaker = None;
        self.highest = Some((0, ours));
        self.used.push(ours);
        self.used.retain(|used| ours.wrapping_sub(*used) < 200);
    }

    /// The same for a report, which is about this stream or about what the phone says.
    pub fn check_report(&mut self, report: &[u8]) {
        assert!(report.len() <= SOUND_PACKET_BYTES, "it is too long");
        let (mut rest, mut kinds) = (report, Vec::new());
        while !rest.is_empty() {
            assert_eq!(rest[0] >> 6, 2, "it has another version");
            self.is_ours(rest, 4);
            kinds.push(rest[1]);
            let length = 4 + 4 * usize::from(number(rest));
            rest = rest
                .split_at_checked(length)
                .expect("it says how long it is")
                .1;
        }
        // Of one that sends or of one that only hears, then a name, and in the end a goodbye.
        assert!(matches!(
            kinds.as_slice(),
            [200 | 201, 202] | [200 | 201, 202, 203]
        ));
    }

    fn is_ours(&mut self, packet: &[u8], place: usize) {
        let source = word(packet, place);
        let ours = *self.source.get_or_insert(source);
        assert_eq!(source, ours, "it has another source");
    }
}

/// Whether this is the end of it, as it is or from one kind of G.711 to the other.
fn ends_with(said: &[u8], heard: &[u8]) -> bool {
    let said = &said[said.len() - heard.len()..];
    let pairs = || said.iter().zip(heard);
    said == heard
        || pairs().all(|(said, heard)| is_alike(*said, *heard))
        || pairs().all(|(said, heard)| is_alike(*heard, *said))
}

/// Both are as loud as each other, as far as the steps of the two allow, and on the same side.
fn is_alike(a_law: u8, u_law: u8) -> bool {
    let (a, u) = (a_law ^ 0x55, !u_law);
    let (segment, step) = (a >> 4 & 7, u32::from(a & 15));
    let a_size = match segment {
        0 => 4 * step + 2,
        _ => (4 * step + 66) << (segment - 1),
    };
    let u_size = ((2 * u32::from(u & 15) + 33) << (u >> 4 & 7)) - 33;
    let is_same_side = (a_law ^ u_law) & 0x80 == 0;
    is_same_side && a_size.abs_diff(u_size) <= (u_size + 33) / 16
}

fn number(packet: &[u8]) -> u16 {
    u16::from_be_bytes([packet[2], packet[3]])
}

fn word(packet: &[u8], place: usize) -> u32 {
    let bytes = packet[place..].first_chunk().expect("it is long enough");
    u32::from_be_bytes(*bytes)
}
