//! Notices a thread that does not move on any more.
//!
//! It counts looks and not seconds. So a machine that was paused loses no calls: everything stood
//! still there, also this.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use tokio::time;

pub const LOOK_EVERY: Duration = Duration::from_secs(1);
/// A thread that has nothing to do beats all the same, so it cannot wait for longer than this.
const LONGEST_WAIT: Duration = Duration::from_millis(500);
/// A thread that has not moved on for this many looks in a row does not come back.
const LOOKS: u32 = 5;

/// How long a thread may wait that has something to do in `next`, or nothing that it knows of.
pub fn wait(next: Option<Duration>) -> Duration {
    next.map_or(LONGEST_WAIT, |next| next.min(LONGEST_WAIT))
}

/// Each thread has one, and beats each time when it begins to look for work again.
#[derive(Debug, Clone, Default)]
pub struct Pulse(Arc<AtomicU64>);

impl Pulse {
    pub fn beat(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Debug, Default)]
pub struct Watchdog {
    threads: Vec<Watched>,
}

#[derive(Debug)]
struct Watched {
    name: &'static str,
    pulse: Pulse,
    last: u64,
    /// For how many looks in a row it has been the same.
    looks: u32,
}

impl Watchdog {
    pub fn watch(&mut self, name: &'static str) -> Pulse {
        let pulse = Pulse::default();
        self.threads.push(Watched {
            name,
            pulse: pulse.clone(),
            last: 0,
            looks: 0,
        });
        pulse
    }

    /// Gives a thread that hangs.
    pub fn look(&mut self) -> Option<&'static str> {
        for thread in &mut self.threads {
            let beats = thread.pulse.0.load(Ordering::Relaxed);
            let is_same = beats == thread.last;
            thread.looks = if is_same { thread.looks + 1 } else { 0 };
            thread.last = beats;
        }
        let hangs = self.threads.iter().find(|thread| thread.looks >= LOOKS);
        hangs.map(|thread| thread.name)
    }

    /// Ends when a thread hangs, and gives its name.
    pub async fn wait_for_hang(&mut self, look_every: Duration) -> &'static str {
        loop {
            // Counted from the last look, so that after a pause there are not several at once.
            time::sleep(look_every).await;
            if let Some(thread) = self.look() {
                return thread;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_hangs_after_five_looks_in_a_row() {
        let mut watchdog = Watchdog::default();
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
