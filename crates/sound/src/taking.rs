//! A message that somebody leaves: which packets belong in it, and where.

use std::time::Duration;

use crate::rtp::{CLOCK, Frame, ticks};

/// How far a packet may be from the time that has passed. Whoever calls writes the timestamps, and
/// a message must not become longer than it took.
const AWAY: u32 = CLOCK as u32;

/// The keys of RFC 4733, 3.2, by their number.
const KEYS: &[u8] = b"0123456789*#ABCD";

#[derive(Debug, Default)]
pub struct Taking {
    /// When the tone was over. `None`: it is not yet, and nothing before it belongs in the message.
    began: Option<Duration>,
    run: Option<Run>,
    /// The timestamp of the last key. It is the same in all the packets of one press.
    key: Option<u32>,
}

/// Packets whose timestamps go together, see `Place::run`.
#[derive(Debug, Clone, Copy)]
struct Run {
    n: u64,
    /// Of its first packet, and where that one is in the message.
    timestamp: u32,
    at: u32,
}

impl Taking {
    pub fn begins(&mut self, now: Duration) {
        self.began.get_or_insert(now);
    }

    /// Where this sound begins, in samples from the beginning of the message. `None`: it is not a
    /// part of it.
    pub fn place(&mut self, now: Duration, frame: &Frame) -> Option<u32> {
        let passed = ticks(now.saturating_sub(self.began?));
        let (n, timestamp) = (frame.place.run, frame.header.timestamp);
        let known = self.run.filter(|run| run.n == n);
        let at = known.map(|run| {
            let after = timestamp.wrapping_sub(run.timestamp).cast_signed();
            i64::from(run.at) + i64::from(after)
        });
        let fits = |at: &i64| at.abs_diff(passed.into()) <= AWAY.into();
        if let Some(at) = at.filter(fits) {
            // One that comes before the first one is from the greeting.
            return u32::try_from(at).ok();
        }
        self.run = Some(Run {
            n,
            timestamp,
            at: passed,
        });
        Some(passed)
    }

    /// The character on the key, once for each time that it is pressed.
    pub fn key(&mut self, frame: &Frame, event: u8) -> Option<u8> {
        self.began?;
        let is_new = self.key.replace(frame.header.timestamp) != Some(frame.header.timestamp);
        KEYS.get(usize::from(event)).copied().filter(|_| is_new)
    }
}
