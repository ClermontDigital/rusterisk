//! `rusterisk-engine healthcheck`: whether the engine that is process 1 of this container works.
//!
//! The engine opens all its ports, waits a while for its disk, and only then starts its threads.
//! When one of them stands still, the watchdog ends the program. So it works if all of them have
//! been running for a while, and the kernel knows since when. An open port alone says nothing. The
//! engine writes nothing for this, so nothing can be left from the one before it. It does not see a
//! disk that hangs, because calls go on without one, nor a main thread that stands still, because
//! that one is the watchdog.

use std::{fs, path::Path, time::Duration};

use thiserror::Error;

use crate::watchdog::WATCHED;

/// Longer than an engine lives with a thread that stands still from its start: a test holds that.
/// One that stands still soon after it is found by `deploy/replace`, which looks again 12 s later.
/// Whoever changes one of these times has to look at the others.
const LONG_ENOUGH: Duration = Duration::from_secs(10);
/// The kernel counts in hundredths of a second, on every machine that Rusterisk is built for.
const TICKS_PER_SECOND: u64 = 100;

#[derive(Debug, PartialEq, Eq, Error)]
pub enum Unwell {
    #[error("the kernel does not say which threads process 1 has")]
    Unknown,
    #[error(
        "process 1 has no {0} thread: the engine has not begun yet, or it is not process 1 of this \
         container"
    )]
    Missing(&'static str),
    #[error(
        "the {0} thread has been running for less than {least} seconds",
        least = LONG_ENOUGH.as_secs()
    )]
    New(&'static str),
}

/// `proc` is where the kernel says what is running.
pub fn check(proc: &Path) -> Result<(), Unwell> {
    // It has just begun, so this is the time now.
    let this = task(&proc.join("self")).ok_or(Unwell::Unknown)?;
    let tasks = fs::read_dir(proc.join("1/task")).map_err(|_| Unwell::Unknown)?;
    // One that ends in the meantime is not there any more.
    let tasks: Vec<_> = tasks.flatten().filter_map(|it| task(&it.path())).collect();
    for name in WATCHED {
        let same = tasks.iter().filter(|task| task.name == name);
        let began = same.map(|task| task.began).max();
        let began = began.ok_or(Unwell::Missing(name))?;
        if this.began.saturating_sub(began) < LONG_ENOUGH.as_secs() * TICKS_PER_SECOND {
            return Err(Unwell::New(name));
        }
    }
    Ok(())
}

struct Task {
    name: String,
    /// Counted from the start of the machine, so setting its clock changes nothing.
    began: u64,
}

/// See proc(5), `/proc/pid/stat`.
fn task(folder: &Path) -> Option<Task> {
    let stat = fs::read(folder.join("stat")).ok()?;
    let stat = String::from_utf8_lossy(&stat);
    // The name can hold anything, also spaces and brackets.
    let (front, behind) = stat.rsplit_once(')')?;
    let (_, name) = front.split_once('(')?;
    // This is field 22, and field 3 is the first one behind the name.
    let began = behind.split_ascii_whitespace().nth(22 - 3)?;
    Some(Task {
        name: name.into(),
        began: began.parse().ok()?,
    })
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::{END_AFTER_HANG, LAST_LINES, PATIENCE, watchdog::LOOKS};

    /// When the check begins.
    const NOW: u64 = 5_000_000;

    /// What the kernel says about threads with these names that have been running for so many
    /// hundredths of a second.
    fn proc(threads: &[(&str, u64)]) -> TempDir {
        let proc = TempDir::new().unwrap();
        let says = |folder: &str, name: &str, began: u64| {
            let folder = proc.path().join(folder);
            fs::create_dir_all(&folder).unwrap();
            // Every other field has a number that is wrong.
            let stat = format!(
                "7 ({name}) S 1 1 1 0 -1 4194304 100 0 0 0 12 8 0 0 20 0 9 0 {began} 9999 300 1 1\n"
            );
            fs::write(folder.join("stat"), stat).unwrap();
        };
        says("self", "rusterisk-engin", NOW);
        says("1/task/1", "rusterisk-engin", 1);
        for (id, (name, ran)) in threads.iter().enumerate() {
            says(&format!("1/task/{}", id + 20), name, NOW - ran);
        }
        proc
    }

    fn all(ran: u64) -> Vec<(&'static str, u64)> {
        WATCHED.map(|name| (name, ran)).to_vec()
    }

    #[test]
    fn it_works_once_all_threads_have_been_running_for_ten_seconds() {
        let says = |threads: &[(&str, u64)]| check(proc(threads).path());
        assert_eq!(says(&all(1000)), Ok(()));
        assert_eq!(says(&all(999)), Err(Unwell::New("exchange")));
        assert_eq!(says(&all(0)), Err(Unwell::New("exchange")));
        assert_eq!(says(&[]), Err(Unwell::Missing("exchange")));
        // Its ports are open, and it waits for the disk.
        assert_eq!(says(&[("disk", 1000)]), Err(Unwell::Missing("exchange")));
        for (at, name) in WATCHED.into_iter().enumerate() {
            let mut threads = all(1000);
            threads[at].1 = 999;
            assert_eq!(says(&threads), Err(Unwell::New(name)));
            // Another one with the same name does not hide it.
            threads.push((name, 2000));
            assert_eq!(says(&threads), Err(Unwell::New(name)));
            let mut threads = all(1000);
            threads.remove(at);
            assert_eq!(says(&threads), Err(Unwell::Missing(name)));
        }
    }

    #[test]
    fn a_name_can_hold_spaces_and_brackets() {
        for name in ["a b", ") S 1", "x) (network", ")", "("] {
            let mut threads = all(1000);
            threads.push((name, 5));
            assert_eq!(check(proc(&threads).path()), Ok(()), "{name}");
            let alone = proc(&[(name, 5)]);
            let task = task(&alone.path().join("1/task/20")).unwrap();
            assert_eq!((task.name.as_str(), task.began), (name, NOW - 5));
        }
    }

    #[test]
    fn without_an_answer_of_the_kernel_it_does_not_count_as_well() {
        let nothing = TempDir::new().unwrap();
        assert_eq!(check(nothing.path()), Err(Unwell::Unknown));
        let proc = proc(&all(1000));
        fs::write(proc.path().join("1/task/21/stat"), "7 (link) S 1").unwrap();
        assert_eq!(check(proc.path()), Err(Unwell::Missing("link")));
        // It names no threads, or not itself.
        let [here, away] = ["1", "2"].map(|folder| proc.path().join(folder));
        fs::rename(&here, &away).unwrap();
        assert_eq!(check(proc.path()), Err(Unwell::Unknown));
        fs::rename(&away, &here).unwrap();
        fs::write(proc.path().join("self/stat"), "").unwrap();
        assert_eq!(check(proc.path()), Err(Unwell::Unknown));
    }

    /// Otherwise it would count as well for a moment, before the watchdog ends it.
    #[test]
    fn an_engine_with_a_thread_that_never_moves_ends_before_that() {
        // It can move once at its start, and then the first look does not count.
        let found = PATIENCE.look_every * (LOOKS + 1);
        let ended = found + END_AFTER_HANG + LAST_LINES;
        assert!(ended < LONG_ENOUGH, "{ended:?}");
    }
}
