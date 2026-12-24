//! Keeps panics from filling the log.
//!
//! Most of them end one call and no more, so the same one can come again and again. Rust writes
//! about each of them, and soon nothing else would be left in the log.

use std::{
    collections::BTreeMap,
    io::{self, Write},
    panic,
    sync::{Mutex, PoisonError},
    time::Duration,
};

use crate::{complaints::Complaints, world::Clock};

/// How many from the same place are written in any case. The first ones say the most.
const IN_FULL: usize = 10;

/// The file, the line and the column.
type Place = (Box<str>, u32, u32);

/// By the place they come from. The program has only so many of those.
#[derive(Default)]
struct Panics(BTreeMap<Option<Place>, (usize, Complaints)>);

impl Panics {
    /// Counts one more. If it has to be written, gives how many from there were not, since the last
    /// one that was.
    fn add(&mut self, place: Option<Place>, since_start: Duration) -> Option<u64> {
        let (count, others) = self.0.entry(place).or_default();
        *count = count.saturating_add(1);
        if *count < IN_FULL {
            return Some(0);
        }
        others.add(since_start)
    }
}

/// From now on, in all threads.
pub fn limit() {
    let (clock, panics) = (Clock::start(), Mutex::new(Panics::default()));
    let write = panic::take_hook();
    panic::set_hook(Box::new(move |panic| {
        let place = panic.location();
        let place = place.map(|at| (at.file().into(), at.line(), at.column()));
        let now = clock.now().since_start;
        // Not locked while it writes. If nobody reads the log, that would hold up all others.
        let mut all = panics.lock().unwrap_or_else(PoisonError::into_inner);
        let unsaid = all.add(place, now);
        drop(all);
        let Some(unsaid) = unsaid else {
            return;
        };
        write(panic);
        if unsaid > 0 {
            // A panic in here would end the program.
            let _ = writeln!(
                io::stderr(),
                "{unsaid} more from this place were not written"
            );
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_ten_of_each_place_are_written_and_then_one_in_ten_seconds() {
        let mut panics = Panics::default();
        let mut add = |line, milliseconds| {
            let place = Some(("exchange.rs".into(), line, 5));
            panics.add(place, Duration::from_millis(milliseconds))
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
}
