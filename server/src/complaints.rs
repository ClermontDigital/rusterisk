use std::time::Duration;

use tokio::time::Instant;
use tracing::warn;

/// How often the log hears about the same kind of trouble.
const COMPLAIN_EVERY: Duration = Duration::from_secs(60);

/// Keeps a flood of problems from becoming a flood of log lines.
#[derive(Default)]
pub struct Complaints {
    last: Option<Instant>,
    unsaid: u64,
}

impl Complaints {
    pub fn add(&mut self, problem: &str) {
        if self
            .last
            .is_none_or(|last| last.elapsed() >= COMPLAIN_EVERY)
        {
            warn!(also = self.unsaid, "{problem}");
            self.last = Some(Instant::now());
            self.unsaid = 0;
        } else {
            self.unsaid += 1;
        }
    }
}
