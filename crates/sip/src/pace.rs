//! How often somebody may do something within a second.

use std::{collections::VecDeque, time::Duration};

const WITHIN: Duration = Duration::from_secs(1);

/// When somebody has done it within the last second, oldest first.
#[derive(Debug, Clone, Default)]
pub struct Pace(VecDeque<Duration>);

impl Pace {
    pub fn has_room(&mut self, now: Duration, most: usize) -> bool {
        let is_over = |time: &Duration| time.saturating_add(WITHIN) <= now;
        while self.0.front().is_some_and(is_over) {
            self.0.pop_front();
        }
        self.0.len() < most
    }

    /// Counts one more, unless there is no room for it.
    pub fn take(&mut self, now: Duration, most: usize) -> bool {
        let has_room = self.has_room(now, most);
        if has_room {
            self.0.push_back(now);
        }
        has_room
    }

    /// How much memory it takes up, apart from itself.
    pub fn bytes(&self) -> usize {
        self.0.capacity() * size_of::<Duration>()
    }
}
