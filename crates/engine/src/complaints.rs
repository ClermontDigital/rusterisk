//! Keeps a flood of problems from becoming a flood of log lines, or a line that nobody can read.

use std::{fmt::Display, time::Duration};

const COMPLAIN_EVERY: Duration = Duration::from_secs(10);
/// So many names are in one line at most.
const NAMES: usize = 10;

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

/// The first ones of these, and how many more there are.
pub fn first_names(names: impl IntoIterator<Item = impl Display>) -> String {
    let mut names = names.into_iter();
    let first = names.by_ref().take(NAMES).map(|name| name.to_string());
    let mut text = first.collect::<Vec<_>>().join(", ");
    let more = names.count();
    if more > 0 {
        text.push_str(&format!(" and {more} more"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_has_room_for_ten_names() {
        assert_eq!(first_names([0; 0]), "");
        assert_eq!(first_names([201]), "201");
        assert_eq!(first_names(1..=10), "1, 2, 3, 4, 5, 6, 7, 8, 9, 10");
        assert_eq!(
            first_names(1..=500),
            "1, 2, 3, 4, 5, 6, 7, 8, 9, 10 and 490 more"
        );
    }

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
