//! Reports about the sound (RTCP, RFC 3550). Phones show from them how good a call is.

use std::time::Duration;

use types::Now;

/// On average. Each time it is up to half of this more or less.
const EVERY: Duration = Duration::from_secs(5);

const SENDER_REPORT: u8 = 200;
const RECEIVER_REPORT: u8 = 201;
const DESCRIPTION: u8 = 202;
const GOODBYE: u8 = 203;

/// From 1900, where the clock of the reports begins, to 1970.
const SECONDS_BEFORE_1970: i128 = 2_208_988_800;

/// What we sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sent {
    /// What the timestamp of a packet would be now.
    pub timestamp: u32,
    pub packets: u32,
    pub bytes: u32,
}

/// What came from the other side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Heard {
    pub source: u32,
    /// Since the last report, of 256.
    pub lost_lately: u8,
    pub lost: u64,
    pub highest: u64,
    pub jitter: u64,
    /// The clock in its last report, and how long ago that came.
    pub clock: Option<(u32, Duration)>,
}

/// How long until the next report. `random` keeps many reports from going out at the same moment.
pub fn wait(random: u16) -> Duration {
    EVERY / 2 + EVERY * u32::from(random) / u32::from(u16::MAX)
}

/// Writes one report. `name` stays the same for the whole call.
pub fn write(
    now: Now,
    (source, name): (u32, u64),
    sent: Option<Sent>,
    heard: Option<Heard>,
    is_last: bool,
) -> Vec<u8> {
    let mut report = source.to_be_bytes().to_vec();
    let kind = match sent {
        Some(sent) => {
            report.extend(clock(now).to_be_bytes());
            report.extend(sent.timestamp.to_be_bytes());
            report.extend(sent.packets.to_be_bytes());
            report.extend(sent.bytes.to_be_bytes());
            SENDER_REPORT
        }
        None => RECEIVER_REPORT,
    };
    if let Some(heard) = heard {
        // The highest number that fits, as the field has a sign and 24 bits.
        let lost = heard.lost.min(0x7f_ffff) as u32;
        let (clock, ago) = heard.clock.unwrap_or_default();
        report.extend(heard.source.to_be_bytes());
        report.extend((u32::from(heard.lost_lately) << 24 | lost).to_be_bytes());
        report.extend((heard.highest as u32).to_be_bytes());
        report.extend((heard.jitter as u32).to_be_bytes());
        report.extend(clock.to_be_bytes());
        report.extend(((ago.as_micros() * 65_536 / 1_000_000) as u32).to_be_bytes());
    }
    let mut packet = Vec::with_capacity(96);
    add(&mut packet, kind, u8::from(heard.is_some()), &report);

    let name = format!("{name:016x}");
    let mut description = source.to_be_bytes().to_vec();
    description.extend([1, 16]);
    description.extend(name.as_bytes());
    // The end of the list, filled up to 4 bytes.
    description.extend([0, 0]);
    add(&mut packet, DESCRIPTION, 1, &description);

    if is_last {
        add(&mut packet, GOODBYE, 1, &source.to_be_bytes());
    }
    packet
}

/// `content` has a multiple of 4 bytes.
fn add(packet: &mut Vec<u8>, kind: u8, count: u8, content: &[u8]) {
    let words = (content.len() / 4) as u16;
    packet.extend([0x80 | count, kind]);
    packet.extend(words.to_be_bytes());
    packet.extend(content);
}

/// Seconds since 1900 in the upper half, and parts of a second in the lower one. It begins again in
/// 2036, as the RFC wants.
fn clock(now: Now) -> u64 {
    let nanoseconds = now.wall.as_nanosecond() + SECONDS_BEFORE_1970 * 1_000_000_000;
    ((nanoseconds << 32) / 1_000_000_000) as u64
}

/// What we need of a report: who speaks, and the middle of its clock, which goes back to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    pub source: u32,
    pub middle: u32,
}

/// `None` if these are no reports. The clock is there only if the phone sends sound.
pub fn read(mut packet: &[u8]) -> Option<Option<Clock>> {
    if !matches!(packet.get(1), Some(&(SENDER_REPORT | RECEIVER_REPORT))) {
        return None;
    }
    let mut clock = None;
    while !packet.is_empty() {
        let ([flags, kind, high, low], _) = packet.split_first_chunk()?;
        if flags >> 6 != 2 {
            return None;
        }
        let length = 4 + 4 * usize::from(u16::from_be_bytes([*high, *low]));
        let (report, rest) = packet.split_at_checked(length)?;
        if *kind == SENDER_REPORT {
            let ([.., s0, s1, s2, s3, _, _, m0, m1, m2, m3], _) =
                report.split_first_chunk::<14>()?;
            clock = Some(Clock {
                source: u32::from_be_bytes([*s0, *s1, *s2, *s3]),
                middle: u32::from_be_bytes([*m0, *m1, *m2, *m3]),
            });
        }
        packet = rest;
    }
    Some(clock)
}

#[cfg(test)]
mod tests;
