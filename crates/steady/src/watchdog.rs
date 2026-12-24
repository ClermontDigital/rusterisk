//! Notices a thread that does not move on any more.
//!
//! It counts looks and not seconds. So a machine that was paused loses nothing: everything stood
//! still there, also this.

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

/// Each thread has one, and beats each time when it begins to look for work again. One that has
/// nothing to do has to beat all the same, more often than somebody looks.
#[derive(Debug, Clone, Default)]
pub struct Pulse(Arc<AtomicU64>);

impl Pulse {
    pub fn beat(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Debug)]
pub struct Watchdog {
    threads: Vec<Watched>,
    /// A thread that has not moved on for this many looks in a row does not come back.
    looks: u32,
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
    /// For how many looks in a row a thread may stand still before it counts as one that hangs.
    pub fn new(looks: u32) -> Self {
        let threads = Vec::new();
        Self { threads, looks }
    }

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
        let mut threads = self.threads.iter();
        let hangs = threads.find(|thread| thread.looks >= self.looks);
        hangs.map(|thread| thread.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_hangs_after_as_many_looks_in_a_row_as_it_is_given() {
        for looks in [1, 2, 5] {
            let mut watchdog = Watchdog::new(looks);
            let (busy, slow) = (watchdog.watch("busy"), watchdog.watch("slow"));
            for _ in 0..3 {
                slow.beat();
                // The first look sees that it has moved, and the others see that it has not.
                for _ in 0..looks {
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
    }
}
