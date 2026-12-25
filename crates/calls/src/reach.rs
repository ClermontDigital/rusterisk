//! Whether anybody is still there in a call for help. It ends by itself only when that could be said
//! of none of its ends for a long time.
//!
//! Somebody who cannot speak may be there all the same, and so may somebody whose phone replies to
//! no question. So an end counts as gone only as long as nothing comes of either, and one end that
//! is there is enough for both.

use std::time::Duration;

use types::{
    LegId, Presence, SignalEvent, SoundEvent,
    limits::{EMERGENCY_ASKED_EVERY, EMERGENCY_UNREACHABLE},
};

/// The first end is the one that has called.
#[derive(Debug)]
pub struct Reach {
    ends: Vec<End>,
    asks_at: Duration,
}

/// Sound says again and again that nothing comes from an end, and signalling that it has not
/// replied. Neither says when that is over. So what counts is until when it was so.
#[derive(Debug)]
struct End {
    leg: LegId,
    /// When something came from it for the last time.
    seen: Duration,
    /// Until then, it has sent no sound since.
    silent_until: Duration,
    /// Until then, no question to it had a reply that counts.
    mute_until: Duration,
}

impl Reach {
    pub fn new(now: Duration) -> Self {
        Self {
            ends: Vec::new(),
            asks_at: now.saturating_add(EMERGENCY_ASKED_EVERY),
        }
    }

    pub fn joins(&mut self, leg: LegId, now: Duration) {
        self.ends.push(End {
            leg,
            seen: now,
            silent_until: now,
            mute_until: now,
        });
    }

    /// The next questions go out when the usual time is over, counted from now.
    pub fn begins_to_ask(&mut self, now: Duration) {
        self.asks_at = now.saturating_add(EMERGENCY_ASKED_EVERY);
    }

    pub fn asks_at(&self) -> Duration {
        self.asks_at
    }

    /// Which ends are asked now whether they are there. That is all of them or none.
    pub fn asks(&mut self, now: Duration) -> Vec<LegId> {
        if now < self.asks_at {
            return Vec::new();
        }
        self.begins_to_ask(now);
        self.ends.iter().map(|end| end.leg).collect()
    }

    pub fn signal(&mut self, event: &SignalEvent, now: Duration) {
        let Some(end) = self.end(event.leg()) else {
            return;
        };
        match event {
            SignalEvent::Asked { phone, .. } => match phone {
                Presence::Replied | Presence::Outside => end.seen = now,
                Presence::Gone | Presence::Mute => end.mute_until = now,
            },
            // Nothing but the end itself can have sent this.
            SignalEvent::Confirmed { .. }
            | SignalEvent::Offered { .. }
            | SignalEvent::Accepted { .. }
            | SignalEvent::Transfer { .. } => end.seen = now,
            _ => {}
        }
    }

    pub fn sound(&mut self, event: &SoundEvent, now: Duration) {
        let Some(end) = self.end(event.leg()) else {
            return;
        };
        match event {
            SoundEvent::FirstSound { .. } => end.seen = now,
            SoundEvent::Quiet { since, .. } => {
                end.seen = end.seen.max(*since);
                end.silent_until = now;
            }
            _ => {}
        }
    }

    fn end(&mut self, leg: Option<LegId>) -> Option<&mut End> {
        let mut ends = self.ends.iter_mut();
        ends.find(|end| Some(end.leg) == leg)
    }

    /// Nobody was there for so long that nobody will come back. `hears_caller`: sound listens to
    /// whoever has called. Until it does, nothing can come from there, and nobody says so.
    pub fn is_lost(&self, hears_caller: bool, now: Duration) -> bool {
        let Some(seen) = self.ends.iter().map(|end| end.seen).max() else {
            return false;
        };
        let over = seen.saturating_add(EMERGENCY_UNREACHABLE);
        self.ends.iter().enumerate().all(|(n, end)| {
            let is_heard = n > 0 || hears_caller;
            let silent_until = if is_heard { end.silent_until } else { now };
            silent_until.min(end.mute_until) >= over
        })
    }
}
