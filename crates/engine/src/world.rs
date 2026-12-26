//! The real clock and real randomness, for the parts that have neither.

use std::{
    fs::{self, File},
    io::{self, Read as _},
    time::{Duration, Instant, SystemTime},
};

use tracing::warn;
use types::{FileSum, Now, Random, Timestamp};

use crate::kept::Id;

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

    /// For whoever counts from there by itself.
    pub fn began(&self) -> Instant {
        self.start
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
pub fn boot() -> Option<Box<str>> {
    let id = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    Some(id.trim().into())
}

/// Where a unit of the machine writes at each boot which one it is. The folder is in memory, so it is
/// gone with the machine and never on a copy of its disk.
const MACHINE: &str = "/run/rusterisk/machine";
/// More than an ID has.
const LONGEST_ID: u64 = 1024;

/// `None`: nobody knows it.
pub fn machine() -> Option<Id> {
    let mut id = String::new();
    let file = File::open(MACHINE).ok()?;
    file.take(LONGEST_ID).read_to_string(&mut id).ok()?;
    Id::parse(&id)
}

/// So much of the sum of a program says which one it is.
const OF_SUM: usize = 12;

/// The version of this engine and the beginning of the sum of its program, such as
/// `0.1.0 3f9c0a17b2de`, because two programs can have the same version. It says which repairs are
/// missing, so it stays on this machine: no phone hears it, and no stranger.
pub fn release() -> Box<str> {
    // The one that runs, also if there is another one in its place by now.
    release_of("/proc/self/exe")
}

fn release_of(program: &str) -> Box<str> {
    let version = env!("CARGO_PKG_VERSION");
    match File::open(program).and_then(FileSum::read) {
        Ok(sum) => {
            let sum: String = sum.to_string().chars().take(OF_SUM).collect();
            format!("{version} {sum}").into()
        }
        Err(error) => {
            warn!(%error, "the engine cannot read its own program, so only its version counts");
            version.into()
        }
    }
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

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn a_program_that_cannot_be_read_has_only_a_version() {
        let folder = TempDir::new().unwrap();
        let release_of = |path: &str| release_of(folder.path().join(path).to_str().unwrap());
        fs::write(folder.path().join("program"), "abc").unwrap();
        let version = env!("CARGO_PKG_VERSION");
        assert_eq!(*release_of("program"), format!("{version} ba7816bf8f01"));
        // The folder can be opened, and still not be read.
        for path in ["another", ""] {
            assert_eq!(&*release_of(path), version);
        }
    }
}
