//! Whether anybody is still there in a call for help. It ends by itself only when that could be said
//! of none of its ends for a long time.
//!
//! Somebody who cannot speak may be there all the same, and so may somebody whose phone replies to
//! no question. So an end counts as gone only as long as nothing comes of either, and one end that
//! is there is enough for both.
//!
//! But a machine can say for ever that it is there. So a call from which nothing was heard for as
//! long as the longest of all others may last is over as well, whatever is replied.

use std::time::Duration;

use types::{
    LegId, Presence, SignalEvent, SoundEvent,
    limits::{
        EMERGENCY_ASKED_EVERY, EMERGENCY_QUIET_BEFORE_ASKING, EMERGENCY_UNREACHABLE, LONGEST_CALL,
    },
};

/// Sound says again after `EMERGENCY_QUIET_BEFORE_ASKING` that nothing comes. It can be a moment
/// late.
const SILENT_FOR: Duration = EMERGENCY_QUIET_BEFORE_ASKING.saturating_add(Duration::from_secs(2));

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
    /// The same, but only sound or a report about it.
    heard: Duration,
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
            heard: now,
            silent_until: Duration::ZERO,
            mute_until: Duration::ZERO,
        });
    }

    /// The next questions go out when the usual time is over, counted from now.
    pub fn begins_to_ask(&mut self, now: Duration) {
        self.asks_at = now.saturating_add(EMERGENCY_ASKED_EVERY);
    }

    pub fn asks_at(&self) -> Duration {
        self.asks_at
    }

    /// Which ends are asked now whether they are there. Of one that is heard the reply would say
    /// nothing new, and a line should get nothing that the call does not need. `hears_caller` is as
    /// in `is_lost`.
    pub fn asks(&mut self, hears_caller: bool, now: Duration) -> Vec<LegId> {
        if now < self.asks_at {
            return Vec::new();
        }
        self.begins_to_ask(now);
        let ends = self.ends.iter().enumerate();
        let silent = ends.filter(|(n, end)| {
            let is_silent = now < end.silent_until.saturating_add(SILENT_FOR);
            is_silent || !is_heard(*n, hears_caller)
        });
        silent.map(|(_, end)| end.leg).collect()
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
            SoundEvent::FirstSound { .. } => {
                end.seen = now;
                end.heard = now;
                end.silent_until = Duration::ZERO;
            }
            SoundEvent::Quiet { since, .. } => {
                end.seen = end.seen.max(*since);
                end.heard = end.heard.max(*since);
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
        let ends = || {
            self.ends.iter().enumerate().map(|(n, end)| {
                let is_heard = is_heard(n, hears_caller);
                (end, if is_heard { end.silent_until } else { now })
            })
        };
        // The last time that somebody was there, and until when it is known that nobody is.
        let seen = ends().map(|(end, _)| end.seen).max();
        let unreachable = ends().map(|(end, silent)| silent.min(end.mute_until)).min();
        let heard = ends().map(|(end, _)| end.heard).max();
        let silent = ends().map(|(_, silent)| silent).min();
        let is_over = |last: Option<Duration>, until: Option<Duration>, longest| {
            let over = last.map(|last| last.saturating_add(longest));
            over.is_some() && until >= over
        };
        is_over(seen, unreachable, EMERGENCY_UNREACHABLE) || is_over(heard, silent, LONGEST_CALL)
    }
}

/// Whether sound listens to this end.
fn is_heard(n: usize, hears_caller: bool) -> bool {
    n > 0 || hears_caller
}
