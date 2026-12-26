//! A few megabytes that are there only to be given up. When something else has filled the disk, the
//! engine can still write down which site it uses, or that somebody has called for help.

use std::{io, time::Duration};

use tracing::warn;

use super::Files;

const RESERVE: &str = "reserve";
const NEW: &str = "reserve.new";
const PART: usize = 1024 * 1024;
/// Enough for two of the largest sites.
const PARTS: usize = 8;
const LOOK_EVERY: Duration = Duration::from_secs(60);

#[derive(Debug, Default)]
pub struct Reserve {
    look_at: Duration,
    /// At the last look.
    was_there: bool,
    /// The disk had no room for it then.
    is_missing: bool,
}

impl Reserve {
    pub fn next_due(&self) -> Duration {
        self.look_at
    }

    /// Makes it if it is not there, or not any more.
    pub fn due(&mut self, files: &impl Files, now: Duration) {
        if self.look_at <= now {
            self.look_at = now.saturating_add(LOOK_EVERY);
            let made = make(files);
            self.was_there = made.is_ok();
            self.is_missing = made.is_err_and(|error| is_full(&error));
        }
    }

    /// The disk has no room for it. Whoever writes gives it up between two looks as well.
    pub fn is_missing(&self, files: &impl Files) -> bool {
        self.is_missing || (self.was_there && look(files) == Some(false))
    }
}

/// Goes well if there is one already.
fn make(files: &impl Files) -> io::Result<()> {
    if is_there(files) {
        return Ok(());
    }
    let zeros = vec![0; PART];
    let write = || {
        files.remove(NEW)?;
        files.create(NEW)?;
        // Really written, because a file with holes keeps nothing free.
        for _ in 0..PARTS {
            files.append(NEW, &zeros)?;
        }
        files.save(NEW)?;
        files.rename(NEW, RESERVE)?;
        files.save("")
    };
    write().inspect_err(|_| {
        let _ = files.remove(NEW);
    })
}

pub fn is_there(files: &impl Files) -> bool {
    look(files).unwrap_or_default()
}

/// Whether it is there. `None`: nobody can say.
fn look(files: &impl Files) -> Option<bool> {
    let names = files.names("").ok()?;
    Some(names.iter().any(|name| name == RESERVE))
}

pub fn is_full(error: &io::Error) -> bool {
    let full = [io::ErrorKind::StorageFull, io::ErrorKind::QuotaExceeded];
    full.contains(&error.kind())
}

/// Does this, and once more with the room of the reserve if the disk is full.
pub fn with_reserve<T>(
    files: &impl Files,
    mut write: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    let error = match write() {
        Err(error) if is_full(&error) && is_there(files) => error,
        result => return result,
    };
    warn!(%error, "the engine uses its reserve on the disk");
    files.remove(RESERVE)?;
    // Some systems have the room only then.
    files.save("")?;
    write()
}

#[cfg(test)]
mod tests {
    use tempfile::NamedTempFile;

    use super::*;
    use crate::files::{Folder, made_up::MadeUp, read, replace};

    const FILE: &str = "sites/1/current.json";
    const MOST: usize = 100;

    fn at(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn a_full_disk_still_has_room_for_what_is_small() {
        let files = MadeUp::default();
        let mut reserve = Reserve::default();
        reserve.due(&files, at(0));
        assert!(is_there(&files) && !reserve.is_missing(&files));
        assert_eq!(files.used(), PARTS * PART);
        files.limit(files.used());
        for content in [b"first", b"again"] {
            replace(&files, FILE, content).unwrap();
            assert_eq!(read(&files, FILE, MOST).unwrap().unwrap(), content);
            assert!(!is_there(&files));
            // The status says so then.
            assert!(reserve.is_missing(&files));
        }
        // It does not try to make another one all the time.
        let steps = files.steps();
        reserve.due(&files, at(59));
        assert_eq!(files.steps(), steps);
        reserve.due(&files, at(60));
        assert!(files.steps() > steps && reserve.is_missing(&files));
        assert_eq!(files.all(), ["sites", "sites/1", FILE]);

        files.limit(usize::MAX);
        assert_eq!(reserve.next_due(), at(120));
        reserve.due(&files, at(120));
        assert!(is_there(&files) && !reserve.is_missing(&files));
        let steps = files.steps();
        reserve.due(&files, at(180));
        assert_eq!(files.steps(), steps);
    }

    #[test]
    fn it_is_only_for_a_disk_that_is_full() {
        let files = MadeUp::default();
        make(&files).unwrap();
        files.fail(0..usize::MAX);
        assert!(replace(&files, FILE, b"content").is_err());
        assert!(is_there(&files));

        // A disk that can only be read is not a full one.
        let files = MadeUp::default();
        files.fail(0..usize::MAX);
        let mut reserve = Reserve::default();
        reserve.due(&files, at(0));
        assert!(!is_there(&files) && !reserve.is_missing(&files));

        // Nor is one that does not even say what is on it.
        reserve.due(&MadeUp::default(), at(60));
        let no_folder = NamedTempFile::new().unwrap();
        let broken = Folder::open(no_folder.path()).unwrap();
        assert!(broken.names("").is_err() && !reserve.is_missing(&broken));
    }

    /// Half of one must not count as one.
    #[test]
    fn it_is_there_as_a_whole_or_not_at_all() {
        let mut random = types::Repeatable::new(1);
        let files = MadeUp::default();
        make(&files).unwrap();
        for step in 0..files.steps() {
            let files = MadeUp::default();
            files.fail(step..usize::MAX);
            assert!(make(&files).is_err());
            let files = files.power_cut(&mut random);
            make(&files).unwrap();
            assert_eq!(files.used(), PARTS * PART, "after step {step}");
        }
    }
}
