//! RTP (RFC 3550): one packet, all that comes from a phone, and the one stream that it hears.

use std::{ops::Range, time::Duration};

use crate::{
    rtcp::{Clock, Heard, Sent},
    sdp::Codec,
};

/// Timestamps count this many in a second for G.711, for G.722 and for digits.
pub const CLOCK: u128 = 8000;

pub const HEADER: usize = 12;

/// How many packets can be missing before a stream counts as a new one, and how late a packet can
/// be. RFC 3550 suggests both.
const MISSING: i16 = 3000;
const LATE: i16 = 100;

/// Phones stop counting while they are on hold, or begin again somewhere else. When a timestamp is
/// this far from the time that has passed, the stream counts as a new one.
const AWAY_FROM_TIME: u64 = 5 * CLOCK as u64;

/// How far timestamps move in this time. They begin again at 0 after the last one.
pub fn ticks(time: Duration) -> u32 {
    (time.as_micros() * CLOCK / 1_000_000) as u32
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// The first packet after silence.
    pub marker: bool,
    /// Which codec, by the numbers of the SDP.
    pub number: u8,
    pub sequence: u16,
    pub timestamp: u32,
    pub source: u32,
}

impl Header {
    /// Also gives where the sound is. `None` if this is no RTP.
    pub fn read(packet: &[u8]) -> Option<(Self, Range<usize>)> {
        let (head, _) = packet.split_first_chunk::<HEADER>()?;
        let [flags, number, s0, s1, t0, t1, t2, t3, i0, i1, i2, i3] = *head;
        // Reports can come to the same port. They have these numbers (RFC 5761).
        if flags >> 6 != 2 || (192..=223).contains(&number) {
            return None;
        }
        let mut start = HEADER + 4 * usize::from(flags & 0x0f);
        if flags & 0x10 != 0 {
            let (_, extension) = packet.split_at_checked(start)?;
            let ([_, _, high, low], _) = extension.split_first_chunk()?;
            start += 4 + 4 * usize::from(u16::from_be_bytes([*high, *low]));
        }
        let padding = match packet.last() {
            Some(padding) if flags & 0x20 != 0 => usize::from(*padding),
            _ => 0,
        };
        let end = packet.len().checked_sub(padding)?;
        let header = Self {
            marker: number & 0x80 != 0,
            number: number & 0x7f,
            sequence: u16::from_be_bytes([s0, s1]),
            timestamp: u32::from_be_bytes([t0, t1, t2, t3]),
            source: u32::from_be_bytes([i0, i1, i2, i3]),
        };
        (start <= end).then_some((header, start..end))
    }

    /// Puts this header in front of the sound, over whatever was there, and gives the new packet.
    pub fn write(&self, packet: &mut [u8], sound: &Range<usize>) -> Option<Vec<u8>> {
        let packet = packet.get_mut(sound.start.checked_sub(HEADER)?..sound.end)?;
        let (head, _) = packet.split_first_chunk_mut::<HEADER>()?;
        let [s0, s1] = self.sequence.to_be_bytes();
        let [t0, t1, t2, t3] = self.timestamp.to_be_bytes();
        let [i0, i1, i2, i3] = self.source.to_be_bytes();
        let number = self.number & 0x7f | u8::from(self.marker) << 7;
        *head = [0x80, number, s0, s1, t0, t1, t2, t3, i0, i1, i2, i3];
        Some(packet.to_vec())
    }
}

/// Where a packet belongs in what one phone sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// Goes up each time that the phone begins again. Numbers and timestamps of two runs have
    /// nothing to do with each other.
    pub run: u64,
    /// Does not begin again after 65,535.
    pub sequence: u64,
}

/// Sound or a digit of one phone, on its way to another.
#[derive(Debug, Clone)]
pub struct Frame {
    pub place: Place,
    pub header: Header,
    pub codec: Codec,
    /// Where it is in the packet.
    pub sound: Range<usize>,
}

impl Frame {
    fn ticks(&self) -> u32 {
        self.codec.ticks(self.sound.len())
    }
}

/// Everything that comes from one phone. Finds out which packets go together, and leaves out what
/// came twice.
#[derive(Debug, Clone, Default)]
pub struct Incoming {
    run: u64,
    source: Option<Source>,
    /// Of its last report, and when that came.
    clock: Option<(Clock, Duration)>,
}

#[derive(Debug, Clone)]
struct Source {
    id: u32,
    highest: u64,
    /// The packets up to the highest one. The lowest bit is the highest packet.
    seen: u128,
    /// Of the last sound, and when it came.
    timestamp: u32,
    at: Duration,
    /// The number after one that did not fit. If that one comes next, the phone began again.
    after_odd: Option<u16>,
    /// For our reports, as RFC 3550 counts them.
    first: u64,
    received: u64,
    /// In sixteenths.
    jitter: u64,
    /// How many there should have been, and how many came, up to the last report.
    reported: (u64, u64),
}

impl Incoming {
    /// `None` for a packet that nobody should hear. `ticks` is how long its sound is, and 0 for
    /// digits: their timestamp stays where the key was pressed, so it says nothing about the time.
    pub fn take(&mut self, now: Duration, header: &Header, ticks: u32) -> Option<Place> {
        let source = match &mut self.source {
            Some(source) if source.id == header.source => source,
            _ => return Some(self.begin(now, header)),
        };
        let ahead = header.sequence.wrapping_sub(low_bits(source.highest));
        let ahead = ahead.cast_signed();
        let is_new = (1..=MISSING).contains(&ahead);
        if !is_new && !(-LATE..=0).contains(&ahead) {
            // A single stray packet must not move everything, so this takes two in a row.
            if source.after_odd == Some(header.sequence) {
                return Some(self.begin(now, header));
            }
            source.after_odd = Some(header.sequence.wrapping_add(1));
            return None;
        }
        source.after_odd = None;
        let distance = u32::from(ahead.unsigned_abs());
        let sequence = if is_new {
            source.highest += u64::from(distance);
            source.seen = source.seen.checked_shl(distance).unwrap_or(0) | 1;
            source.highest
        } else {
            let bit = 1 << distance;
            if source.seen & bit != 0 {
                return None;
            }
            source.seen |= bit;
            source.highest.checked_sub(u64::from(distance))?
        };
        source.received += 1;
        if ticks != 0 {
            let moved = header
                .timestamp
                .wrapping_sub(source.timestamp)
                .cast_signed();
            let passed = self::ticks(now.saturating_sub(source.at));
            let away = i64::from(moved).abs_diff(i64::from(passed));
            let fits = away <= AWAY_FROM_TIME;
            if !fits && !is_new {
                // It is from before the phone began again.
                return None;
            }
            if fits {
                source.jitter = source.jitter + away - ((source.jitter + 8) >> 4);
            } else {
                self.run += 1;
            }
            source.timestamp = header.timestamp;
            source.at = now;
        }
        Some(Place {
            run: self.run,
            sequence,
        })
    }

    fn begin(&mut self, now: Duration, header: &Header) -> Place {
        self.run += 1;
        let highest = u64::from(header.sequence);
        self.source = Some(Source {
            id: header.source,
            highest,
            // As if all before it had come, because the last run may have their places.
            seen: u128::MAX,
            timestamp: header.timestamp,
            at: now,
            after_odd: None,
            first: highest,
            received: 1,
            jitter: 0,
            reported: (0, 0),
        });
        Place {
            run: self.run,
            sequence: highest,
        }
    }

    pub fn take_clock(&mut self, now: Duration, clock: Clock) {
        self.clock = Some((clock, now));
    }

    /// For the next report. `None` if nothing has come.
    pub fn report(&mut self, now: Duration) -> Option<Heard> {
        let source = self.source.as_mut()?;
        let expected = source.highest - source.first + 1;
        let (expected_before, received_before) = source.reported;
        source.reported = (expected, source.received);
        let lately = expected - expected_before;
        let lost = lately.saturating_sub(source.received - received_before);
        let clock = self.clock.filter(|(clock, _)| clock.source == source.id);
        Some(Heard {
            source: source.id,
            lost_lately: (lost * 256).checked_div(lately).unwrap_or(0).min(255) as u8,
            lost: expected.saturating_sub(source.received),
            highest: source.highest,
            jitter: source.jitter >> 4,
            clock: clock.map(|(clock, at)| (clock.middle, now.saturating_sub(at))),
        })
    }
}

/// The one stream that a phone hears, whoever speaks. Numbers and timestamps are our own. They
/// follow those of the speaker, so a lost packet stays a gap and the phone can hide it.
#[derive(Debug, Clone)]
pub struct Outgoing {
    source: u32,
    /// The highest that we sent.
    sequence: u16,
    /// The highest that we sent, when that was, and how long its sound is.
    timestamp: u32,
    at: Duration,
    ticks: u32,
    speaker: Option<Speaker>,
    /// The last key that went out.
    key: Option<Key>,
    /// The last packet was from a clip.
    is_clip: bool,
    packets: u32,
    bytes: u32,
}

/// Whose sound we pass on, and how far its numbers are from ours.
#[derive(Debug, Clone, Copy)]
struct Speaker {
    run: u64,
    first: u64,
    sequence: u16,
    timestamp: u32,
}

/// All packets of a key have one timestamp, and by that the other end knows that it is one key.
/// Some gateways send keys with a source of their own and sound in between. Each change of the
/// source is a new run, and yet the key has to stay the same.
#[derive(Debug, Clone, Copy)]
struct Key {
    source: u32,
    timestamp: u32,
    /// What we have made of it.
    ours: u32,
}

impl Outgoing {
    /// All of it is random, as RFC 3550 wants.
    pub fn new(now: Duration, source: u32, sequence: u16, timestamp: u32) -> Self {
        Self {
            source,
            sequence,
            timestamp,
            at: now,
            ticks: 0,
            speaker: None,
            key: None,
            is_clip: false,
            packets: 0,
            bytes: 0,
        }
    }

    pub fn source(&self) -> u32 {
        self.source
    }

    /// `None` if nothing was sent.
    pub fn report(&self, now: Duration) -> Option<Sent> {
        let passed = ticks(now.saturating_sub(self.at));
        (self.packets != 0).then_some(Sent {
            timestamp: self.timestamp.wrapping_add(passed),
            packets: self.packets,
            bytes: self.bytes,
        })
    }

    /// Somebody else will speak, or the same one after a while.
    pub fn change_speaker(&mut self) {
        self.speaker = None;
    }

    /// Our header for a frame. `number` is what this phone calls the codec. `None` if the frame is
    /// from before the first one of this speaker that was sent here.
    pub fn pass(&mut self, now: Duration, frame: &Frame, number: u8) -> Option<Header> {
        let Frame { place, header, .. } = frame;
        let known = self.speaker.filter(|speaker| speaker.run == place.run);
        let is_key = frame.codec == Codec::Digits;
        let key = self.key.filter(|key| {
            is_key && (key.source, key.timestamp) == (header.source, header.timestamp)
        });
        let speaker = known.unwrap_or_else(|| {
            // The next packet, and as much later as it really is.
            let passed = ticks(now.saturating_sub(self.at)).max(self.ticks);
            let sequence = self.sequence.wrapping_add(1);
            let timestamp = self.timestamp.wrapping_add(passed);
            let timestamp = key.map_or(timestamp, |key| key.ours);
            Speaker {
                run: place.run,
                first: place.sequence,
                sequence: sequence.wrapping_sub(header.sequence),
                timestamp: timestamp.wrapping_sub(header.timestamp),
            }
        });
        if place.sequence < speaker.first {
            return None;
        }
        self.speaker = Some(speaker);
        let sequence = header.sequence.wrapping_add(speaker.sequence);
        let timestamp = header.timestamp.wrapping_add(speaker.timestamp);
        if is_key {
            let (source, theirs) = (header.source, header.timestamp);
            self.key = Some(Key {
                source,
                timestamp: theirs,
                ours: timestamp,
            });
        }
        if sequence.wrapping_sub(self.sequence).cast_signed() > 0 {
            self.sequence = sequence;
        }
        if timestamp.wrapping_sub(self.timestamp).cast_signed() > 0 {
            self.timestamp = timestamp;
            self.at = now;
            self.ticks = frame.ticks();
        }
        self.is_clip = false;
        self.count(frame.sound.len());
        Some(Header {
            marker: header.marker || known.is_none() && key.is_none(),
            number,
            sequence,
            timestamp,
            source: self.source,
        })
    }

    /// Our header for the next packet of a clip, with so many bytes of G.711. They go by the time
    /// when it was due, so that the phone hears it without a gap if we are a little late.
    pub fn play(&mut self, due: Duration, number: u8, bytes: usize) -> Header {
        let passed = ticks(due.saturating_sub(self.at)).max(self.ticks);
        self.sequence = self.sequence.wrapping_add(1);
        self.timestamp = self.timestamp.wrapping_add(passed);
        self.at = self.at.max(due);
        self.ticks = bytes as u32;
        self.speaker = None;
        let marker = !self.is_clip;
        self.is_clip = true;
        self.count(bytes);
        Header {
            marker,
            number,
            sequence: self.sequence,
            timestamp: self.timestamp,
            source: self.source,
        }
    }

    fn count(&mut self, bytes: usize) {
        self.packets = self.packets.wrapping_add(1);
        self.bytes = self.bytes.wrapping_add(bytes as u32);
    }
}

fn low_bits(sequence: u64) -> u16 {
    sequence as u16
}

#[cfg(test)]
mod tests;
