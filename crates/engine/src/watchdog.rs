//! How closely the engine looks after its threads. The watchdog itself is in `crates/steady`.

use std::time::Duration;

pub use steady::{Pulse, Watchdog};

pub const LOOK_EVERY: Duration = Duration::from_secs(1);
/// A thread that has nothing to do beats all the same, so it cannot wait for longer than this.
const LONGEST_WAIT: Duration = Duration::from_millis(500);
/// A thread that has not moved on for this many looks in a row does not come back.
pub const LOOKS: u32 = 5;

pub const EXCHANGE: &str = "exchange";
pub const LINK: &str = "link";
pub const SOUND: &str = "sound";
pub const APPS: &str = "apps";
pub const NETWORK: &str = "network";
/// Those that it looks after, in the order in which they start. Everything is open before the first
/// one does, and `health.rs` goes by that.
pub const WATCHED: [&str; 5] = [EXCHANGE, LINK, SOUND, APPS, NETWORK];

/// How long a thread may wait that has something to do in `next`, or nothing that it knows of.
pub fn wait(next: Option<Duration>) -> Duration {
    next.map_or(LONGEST_WAIT, |next| next.min(LONGEST_WAIT))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Threads;

    #[test]
    fn a_thread_hangs_after_five_looks_in_a_row() {
        let mut watchdog = Threads::default().watchdog;
        let (busy, slow) = (watchdog.watch("busy"), watchdog.watch("slow"));
        for _ in 0..3 {
            slow.beat();
            // The first look sees that it has moved, and then four see that it has not.
            for _ in 0..5 {
                busy.beat();
                assert_eq!(watchdog.look(), None);
            }
        }
        busy.beat();
        assert_eq!(watchdog.look(), Some("slow"));
        slow.beat();
        busy.beat();
        assert_eq!(watchdog.look(), None);
    }

    #[test]
    fn nobody_waits_for_longer_than_a_beat() {
        assert_eq!(wait(None), LONGEST_WAIT);
        assert_eq!(wait(Some(Duration::MAX)), LONGEST_WAIT);
        assert_eq!(wait(Some(Duration::ZERO)), Duration::ZERO);
        assert!(LONGEST_WAIT < LOOK_EVERY);
    }
}
