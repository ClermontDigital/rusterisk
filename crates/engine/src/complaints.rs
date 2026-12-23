//! Keeps a flood of problems from becoming a flood of log lines.

use std::time::Duration;

const COMPLAIN_EVERY: Duration = Duration::from_secs(10);

/// For one kind of problem.
#[derive(Debug, Default)]
pub struct Complaints {
    last: Option<Duration>,
    unsaid: u64,
}

impl Complaints {
    /// Counts one more. If it is time to say it, gives how many were not said since the last time.
    pub fn add(&mut self, since_start: Duration) -> Option<u64> {
        let is_early = |last: Duration| since_start.saturating_sub(last) < COMPLAIN_EVERY;
        if self.last.is_some_and(is_early) {
            self.unsaid = self.unsaid.saturating_add(1);
            return None;
        }
        self.last = Some(since_start);
        Some(std::mem::take(&mut self.unsaid))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_the_first_and_then_one_in_ten_seconds_with_a_count() {
        let mut complaints = Complaints::default();
        let mut at = |milliseconds| complaints.add(Duration::from_millis(milliseconds));
        assert_eq!(at(5), Some(0));
        assert_eq!(at(6), None);
        assert_eq!(at(10_004), None);
        assert_eq!(at(10_005), Some(2));
        assert_eq!(at(20_005), Some(0));
    }
}
