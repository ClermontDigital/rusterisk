//! The real clock and real randomness, for the parts that have neither.

use std::{
    fs, io,
    time::{Duration, Instant, SystemTime},
};

use types::{Now, Random, Timestamp};

/// Every thread has a copy of the same one, so that all of them count from the same start.
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    start: Instant,
}

impl Clock {
    pub fn start() -> Self {
        let start = Instant::now();
        Self { start }
    }

    /// As if the engine had run for some time already.
    #[cfg(test)]
    pub fn started(ago: Duration) -> Self {
        let start = Instant::now().checked_sub(ago).unwrap();
        Self { start }
    }

    pub fn now(&self) -> Now {
        Now {
            since_start: self.start.elapsed(),
            // A clock that is set to a year that cannot be must not end calls.
            wall: Timestamp::try_from(SystemTime::now()).unwrap_or(Timestamp::UNIX_EPOCH),
        }
    }

    /// How long until `due`, which is counted from the start. Nothing if that has passed.
    pub fn until(&self, due: Duration) -> Duration {
        due.saturating_sub(self.start.elapsed())
    }
}

/// Whether one of these is less than a day after the other. The clock can have been set since.
pub fn is_within_a_day(one: Timestamp, other: Timestamp) -> bool {
    one.duration_since(other).as_secs().unsigned_abs() < 24 * 60 * 60
}

/// Which start of the machine this is. All containers on it have the same one. `None`: this system
/// does not say.
pub fn machine() -> Option<Box<str>> {
    let id = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    Some(id.trim().into())
}

pub struct SystemRandom;

impl SystemRandom {
    /// Fails if this machine gives no random bytes. After it has given some once, it always does.
    pub fn new() -> io::Result<Self> {
        let tried = getrandom::fill(&mut [0; 16]);
        tried.map(|()| Self).map_err(io::Error::other)
    }
}

impl Random for SystemRandom {
    fn fill(&mut self, bytes: &mut [u8]) {
        // A secret that can be guessed is worse than an end.
        getrandom::fill(bytes).expect("the system gives random bytes");
    }
}
