//! Keeps faults of ours from filling the log, and from waiting for it.
//!
//! A fault ends one connection and no more, so the same one can come again and again. Without a
//! hook of the front's own, Rust would write each of them straight to the error output, and
//! whoever had the fault would wait there for as long as nobody reads it.
//!
//! A fault says where it was, and nothing of what it had in its hands: what a client has sent
//! never gets into the log this way.

use std::{
    collections::BTreeMap,
    mem, panic,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use crate::{limits, log};

/// The file, the line and the column.
type Place = (Box<str>, u32, u32);

#[derive(Debug, Default)]
struct Seen {
    times: u64,
    /// When one from this place was written last, counted from the start.
    written: Duration,
    /// How many were not written since then.
    unsaid: u64,
}

/// By the place they come from. The program has only so many of those.
#[derive(Debug, Default)]
struct Faults(BTreeMap<Option<Place>, Seen>);

impl Faults {
    /// Counts one more. If it has to be written, gives how many from there were not, since the
    /// last one that was.
    fn add(&mut self, place: Option<Place>, now: Duration) -> Option<u64> {
        let seen = self.0.entry(place).or_default();
        seen.times = seen.times.saturating_add(1);
        let lately = now.saturating_sub(seen.written) < limits::FAULTS_EVERY;
        if seen.times > limits::FAULTS_IN_FULL && lately {
            seen.unsaid = seen.unsaid.saturating_add(1);
            return None;
        }
        seen.written = now;
        Some(mem::take(&mut seen.unsaid))
    }
}

/// What one fault says, if it says anything.
fn say(queue: &steady::Log, faults: &Mutex<Faults>, place: Option<Place>, now: Duration) {
    let unsaid = {
        let mut faults = faults.lock().unwrap_or_else(PoisonError::into_inner);
        faults.add(place.clone(), now)
    };
    let Some(unsaid) = unsaid else {
        return;
    };
    match place {
        Some((file, line, column)) => {
            log::line(
                queue,
                format_args!("a fault of ours at {file}:{line}:{column}"),
            );
        }
        None => log::line(queue, "a fault of ours at a place that is not known"),
    }
    if unsaid > 0 {
        log::line(
            queue,
            format_args!("faults of ours at that place that were not written: {unsaid}"),
        );
    }
}

/// From now on, in all threads: a fault speaks through the log, and only so often from one
/// place.
pub fn limit(queue: steady::Log) {
    let (began, faults) = (Instant::now(), Mutex::new(Faults::default()));
    panic::set_hook(Box::new(move |fault| {
        let place = fault.location();
        let place = place.map(|at| (at.file().into(), at.line(), at.column()));
        say(&queue, &faults, place, began.elapsed());
    }));
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;
    use crate::log::heard::Heard;

    #[test]
    fn the_first_ten_of_each_place_are_written_and_then_one_in_ten_seconds() {
        let mut faults = Faults::default();
        let mut add = |line, milliseconds| {
            let place = Some(("passing.rs".into(), line, 5));
            faults.add(place, Duration::from_millis(milliseconds))
        };
        for time in 0..10 {
            assert_eq!(add(1, time), Some(0));
        }
        for time in 10..10_009 {
            assert_eq!(add(1, time), None);
        }
        // However many there were, one from another place is written.
        assert_eq!(add(2, 10_008), Some(0));
        assert_eq!(add(1, 10_009), Some(9_999));
        assert_eq!(add(1, 10_010), None);
        assert_eq!(add(1, 20_009), Some(1));
    }

    #[test]
    fn a_fault_says_where_it_was_and_how_many_were_not_written() {
        let heard = Heard::reading();
        let faults = Mutex::new(Faults::default());
        let place = || Some(("src/passing.rs".into(), 7, 3));
        for time in 0..15 {
            say(&heard.queue, &faults, place(), Duration::from_secs(time));
        }
        say(&heard.queue, &faults, None, Duration::ZERO);
        let said = heard.said();
        let lines: Vec<&str> = said.lines().collect();
        // Ten in full, five that were too early, and the one from nowhere.
        assert_eq!(lines.len(), 11, "{said}");
        let there = " a fault of ours at src/passing.rs:7:3";
        assert!(
            lines[..10].iter().all(|line| line.ends_with(there)),
            "{said}"
        );
        let nowhere = " a fault of ours at a place that is not known";
        assert!(lines[10].ends_with(nowhere), "{said}");

        // Ten seconds after the last one that was written, which was the tenth.
        say(&heard.queue, &faults, place(), Duration::from_secs(19));
        let said = heard.said();
        let lines: Vec<&str> = said.lines().collect();
        assert_eq!(lines.len(), 2, "{said}");
        assert!(lines[0].ends_with(there), "{said}");
        let count = " faults of ours at that place that were not written: 5";
        assert!(lines[1].ends_with(count), "{said}");
    }

    fn fails() {
        panic!("what a client has sent");
    }

    /// With faults as they really come. For a moment this changes what a fault does in every
    /// test that runs beside this one.
    #[test]
    fn a_fault_speaks_through_the_log_and_says_nothing_of_what_it_held() {
        let heard = Heard::reading();
        let before = panic::take_hook();
        limit(heard.queue.clone());
        let faulty = thread::spawn(|| {
            for _ in 0..12 {
                assert!(panic::catch_unwind(fails).is_err());
            }
        });
        let ended = faulty.join();
        panic::set_hook(before);
        assert!(ended.is_ok());

        let said = heard.said();
        // Another test may have had a fault of its own meanwhile.
        let here = said.lines().filter(|line| line.contains("panics.rs:"));
        let here: Vec<&str> = here.collect();
        assert_eq!(here.len(), 10, "{said}");
        for line in here {
            let (time, rest) = line.split_once(' ').unwrap();
            assert_eq!(time.len(), 20, "{line}");
            assert!(rest.starts_with("a fault of ours at "), "{line}");
        }
        assert!(!said.contains("what a client has sent"), "{said}");
    }
}
