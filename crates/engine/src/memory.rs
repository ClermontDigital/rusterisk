//! How much memory the engine uses, and what it does when that is too much.
//!
//! Nobody can catch that memory has run out: the kernel ends the engine, and all calls with it. So
//! something has to happen before.

use std::{
    fs, mem,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use crate::{queue::Crowd, world::Clock};

const MB: usize = 1024 * 1024;
/// A level begins above the first and is over below the second. The distance keeps it from
/// beginning and ending in turns. The first level is over above what everything with a limit
/// holds together, or it would last for as long as the engine is full.
const TIGHT: (usize, usize) = (300 * MB, 260 * MB);
const SHORT: (usize, usize) = (380 * MB, 330 * MB);
/// Above this, there is only room for calls for help.
const VERY_SHORT: (usize, usize) = (400 * MB, 370 * MB);
/// How long ordinary calls can keep the engine from starting again.
const LONGEST_WAIT: Duration = Duration::from_secs(30 * 60);
/// If a new start does not help, the next one would not help either.
const BETWEEN_STARTS: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    #[default]
    Fine,
    Tight,
    /// No new ordinary calls, but for a few that emergency services may be making, and a new start
    /// as soon as no call is up.
    Short,
    /// Not even those.
    VeryShort,
}

impl Level {
    fn next(self, used: usize) -> Self {
        let is_on = |level, (above, below)| used > above || (self >= level && used >= below);
        if is_on(Self::VeryShort, VERY_SHORT) {
            Self::VeryShort
        } else if is_on(Self::Short, SHORT) {
            Self::Short
        } else if is_on(Self::Tight, TIGHT) {
            Self::Tight
        } else {
            Self::Fine
        }
    }

    /// For the log and for the server.
    pub fn warning(self) -> Option<&'static str> {
        match self {
            Self::Fine => None,
            Self::Tight => Some("The engine uses more memory than it should."),
            Self::Short | Self::VeryShort => Some(
                "The engine is short of memory. It refuses new calls, but not those for help, and \
                 starts again as soon as it can.",
            ),
        }
    }
}

/// Whether the engine has to end now, so that it starts again with its memory free. `short_for` is
/// how long memory has been short, and `up` how long the engine has run.
fn has_to_end(
    short_for: Option<Duration>,
    up: Duration,
    legs: usize,
    emergency_legs: usize,
) -> bool {
    let calls_can_end = legs == 0 || short_for >= Some(LONGEST_WAIT);
    short_for.is_some() && up >= BETWEEN_STARTS && emergency_legs == 0 && calls_can_end
}

/// What the main thread has found, for all others.
#[derive(Debug, Clone, Default)]
pub struct Memory(Arc<Mutex<State>>);

#[derive(Debug, Default)]
struct State {
    level: Level,
    /// Counted from the start of the engine.
    short_since: Option<Duration>,
}

impl Memory {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn level(&self) -> Level {
        self.state().level
    }

    /// As if so much had been found.
    #[cfg(test)]
    pub fn is(&self, level: Level) {
        self.state().level = level;
    }

    /// Gives the level before and the one from now on.
    fn found(&self, now: Duration, used: usize) -> (Level, Level) {
        let mut state = self.state();
        let old = state.level;
        state.level = old.next(used);
        if state.level < Level::Short {
            state.short_since = None;
        } else if state.short_since.is_none() {
            state.short_since = Some(now);
        }
        (old, state.level)
    }

    /// The level, if it is not the last one that `told` has heard of.
    pub fn news(&self, told: &mut Level) -> Option<Level> {
        let level = self.level();
        (mem::replace(told, level) != level).then_some(level)
    }

    /// Only the exchange can ask this, because it knows all legs.
    pub fn has_to_end(&self, now: Duration, legs: usize, emergency_legs: usize) -> bool {
        let short_since = self.state().short_since;
        let short_for = short_since.map(|since| now.saturating_sub(since));
        has_to_end(short_for, now, legs, emergency_legs)
    }
}

/// Says how many bytes the engine uses, if the system says it.
pub type Used = fn() -> Option<usize>;

/// Asks the system once in a while.
pub struct Meter {
    pub memory: Memory,
    /// Memory that is short holds up new calls like a full queue.
    pub crowd: Crowd,
    pub clock: Clock,
    /// `used`, except in tests.
    pub used: Used,
}

impl Meter {
    pub fn look(&self) {
        let Some(used) = (self.used)() else {
            return;
        };
        let (old, new) = self.memory.found(self.clock.now().since_start, used);
        if old == new {
            return;
        }
        match (old >= Level::Short, new >= Level::Short) {
            (false, true) => self.crowd.begin(),
            (true, false) => self.crowd.end(),
            (true, true) | (false, false) => {}
        }
        self.crowd.is_last(new == Level::VeryShort);
    }
}

/// In bytes, without files that the kernel can read again. `None` where the system does not say it
/// like Linux.
pub fn used() -> Option<usize> {
    anonymous(&fs::read_to_string("/proc/self/status").ok()?)
}

fn anonymous(status: &str) -> Option<usize> {
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("RssAnon:"))?;
    let kilobytes: usize = line.trim().strip_suffix(" kB")?.parse().ok()?;
    kilobytes.checked_mul(1024)
}

#[cfg(test)]
mod tests {
    use sip::NewCalls;
    use types::limits;

    use super::*;

    const HOUR: Duration = Duration::from_secs(60 * 60);
    const SECOND: Duration = Duration::from_secs(1);

    /// What has no limit of its own, such as the site and the program itself, is estimated.
    #[test]
    fn everything_that_has_a_limit_fits_below_the_first_level() {
        let legs = (limits::LEGS + limits::EMERGENCY_LEGS) * limits::LEG_BYTES;
        let apps = limits::APP_CONNECTIONS * 64 * 1024;
        let keyless = limits::KEYLESS_CONNECTIONS * 32 * 1024;
        let journal = crate::journal::most_bytes();
        assert!(journal > 30 * MB, "{} MB", journal / MB);
        let voicemail = crate::voicemail::most_bytes();
        assert!(voicemail > MB, "{} KB", voicemail / 1024);
        let sum = legs + apps + keyless + journal + voicemail + 60 * MB;
        assert!(sum < TIGHT.1, "{} MB", sum / MB);
        assert!(SHORT.0 + 100 * MB < limits::MEMORY_BYTES);
        // Each of these can ring as many phones as there can be, and somebody else needs help.
        let calls_back = limits::CALL_BACKS_LET_THROUGH * (1 + limits::PHONES_PER_CALL);
        let last = (calls_back + limits::EMERGENCY_LEGS) * limits::LEG_BYTES;
        assert!(VERY_SHORT.0 + last < limits::MEMORY_BYTES);
    }

    #[test]
    fn a_level_begins_above_one_line_and_is_over_below_another() {
        use Level::{Fine, Short, Tight, VeryShort};
        let mut level = Fine;
        for (used, expected) in [
            (0, Fine),
            (300 * MB, Fine),
            (300 * MB + 1, Tight),
            (260 * MB, Tight),
            (380 * MB, Tight),
            (260 * MB - 1, Fine),
            (299 * MB, Fine),
            (380 * MB + 1, Short),
            (400 * MB, Short),
            (usize::MAX, VeryShort),
            (370 * MB, VeryShort),
            (370 * MB - 1, Short),
            (330 * MB, Short),
            (330 * MB - 1, Tight),
            (380 * MB, Tight),
            (381 * MB, Short),
            (259 * MB, Fine),
        ] {
            level = level.next(used);
            assert_eq!(level, expected, "{used}");
        }
    }

    #[test]
    fn it_ends_only_when_nobody_is_harmed_by_it() {
        let half = HOUR / 2;
        for (short_for, up, legs, emergency_legs, expected) in [
            (Some(Duration::ZERO), HOUR, 0, 0, true),
            (None, 9 * HOUR, 0, 0, false),
            // The next one after an hour at the earliest.
            (Some(half), HOUR - SECOND, 0, 0, false),
            // Ordinary calls can hold it up for half an hour.
            (Some(half - SECOND), 9 * HOUR, 1, 0, false),
            (Some(half), 9 * HOUR, 1, 0, true),
            // A call for help can always hold it up.
            (Some(8 * HOUR), 9 * HOUR, 0, 1, false),
            (Some(8 * HOUR), 9 * HOUR, 200, 1, false),
        ] {
            assert_eq!(
                has_to_end(short_for, up, legs, emergency_legs),
                expected,
                "{short_for:?} {up:?} {legs} {emergency_legs}"
            );
        }
    }

    #[test]
    fn the_wait_begins_when_memory_gets_short_and_not_later() {
        let memory = Memory::default();
        let minute = 60 * SECOND;
        memory.found(HOUR, 381 * MB);
        memory.found(HOUR + 20 * minute, 390 * MB);
        assert!(!memory.has_to_end(HOUR + 29 * minute, 2, 0));
        assert!(memory.has_to_end(HOUR + 30 * minute, 2, 0));
        // When it is short again, it begins anew.
        memory.found(HOUR + 30 * minute, 329 * MB);
        assert!(!memory.has_to_end(2 * HOUR, 0, 0));
        memory.found(2 * HOUR, 381 * MB);
        assert!(!memory.has_to_end(2 * HOUR + 29 * minute, 2, 0));
        assert!(memory.has_to_end(2 * HOUR, 0, 0));
    }

    #[test]
    fn each_level_is_news_once() {
        let (memory, mut told) = (Memory::default(), Level::default());
        for (used, news) in [
            (0, None),
            (301 * MB, Some(Level::Tight)),
            (302 * MB, None),
            (381 * MB, Some(Level::Short)),
            (0, Some(Level::Fine)),
            (0, None),
        ] {
            memory.found(HOUR, used);
            assert_eq!(memory.news(&mut told), news, "{used}");
        }
    }

    #[test]
    fn new_calls_are_held_up_while_it_is_short() {
        let mut meter = Meter {
            memory: Memory::default(),
            crowd: Crowd::default(),
            clock: Clock::start(),
            used: || None,
        };
        let steps: [(Used, _, _); 9] = [
            (|| None, Level::Fine, NewCalls::All),
            (|| Some(301 * MB), Level::Tight, NewCalls::All),
            (|| Some(381 * MB), Level::Short, NewCalls::CallsBack),
            (|| Some(382 * MB), Level::Short, NewCalls::CallsBack),
            (|| Some(401 * MB), Level::VeryShort, NewCalls::OnlyForHelp),
            (|| Some(369 * MB), Level::Short, NewCalls::CallsBack),
            (|| Some(329 * MB), Level::Tight, NewCalls::All),
            (|| Some(401 * MB), Level::VeryShort, NewCalls::OnlyForHelp),
            (|| Some(0), Level::Fine, NewCalls::All),
        ];
        for (used, level, new_calls) in steps {
            meter.used = used;
            meter.look();
            assert_eq!(
                (meter.memory.level(), meter.crowd.new_calls()),
                (level, new_calls)
            );
            assert_eq!(level.warning().is_some(), level != Level::Fine);
        }
    }

    #[test]
    fn reads_what_the_kernel_says() {
        let status =
            "Name:\trusterisk\nVmRSS:\t    5000 kB\nRssAnon:\t     152 kB\nRssFile:\t 9 kB\n";
        assert_eq!(anonymous(status), Some(152 * 1024));
        for other in [
            "",
            "RssAnon:",
            "RssAnon: 152",
            "RssAnon: x kB",
            "VmRSS: 1 kB",
        ] {
            assert_eq!(anonymous(other), None, "{other}");
        }
    }

    /// Not each time, because the other tests can give back a lot at the same moment.
    #[test]
    #[cfg(target_os = "linux")]
    fn what_it_uses_grows_with_what_it_keeps() {
        let grows = |_| {
            let before = used().unwrap();
            let kept = vec![1_u8; 32 * MB];
            used().unwrap() > before + kept.len() / 2
        };
        assert!((0..20).any(grows));
    }
}
