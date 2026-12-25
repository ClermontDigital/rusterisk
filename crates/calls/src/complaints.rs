//! Keeps a flood of faults from becoming a flood of log lines.

use std::time::Duration;

const COMPLAIN_EVERY: Duration = Duration::from_secs(10);

/// For one kind of fault.
#[derive(Debug, Default)]
pub struct Complaints {
    last: Option<Duration>,
    left_out: u64,
}

impl Complaints {
    /// Counts one more. If it is time to say it, gives how many were left out since the last time.
    pub fn add(&mut self, now: Duration) -> Option<u64> {
        let is_early = |last: Duration| now < last.saturating_add(COMPLAIN_EVERY);
        if self.last.is_some_and(is_early) {
            self.left_out = self.left_out.saturating_add(1);
            return None;
        }
        self.last = Some(now);
        Some(std::mem::take(&mut self.left_out))
    }
}
