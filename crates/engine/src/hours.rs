//! Which schedules of the site are closed. The rules know nothing of the clock on the wall, so they
//! are told whenever that changes.

use std::{sync::Arc, time::Duration};

use link::Site;
use types::{Now, ScheduleId};

/// An opening begins and ends with one, in every time zone.
const MINUTE: u64 = 60_000;

pub struct Hours {
    /// The one that the rules use.
    site: Option<Arc<Site>>,
    /// What they were told last. At first they take each schedule for open.
    closed: Vec<ScheduleId>,
    /// When to look again.
    next: Duration,
}

impl Hours {
    pub fn of(site: Option<Arc<Site>>) -> Self {
        Self {
            site,
            closed: Vec::new(),
            next: Duration::ZERO,
        }
    }

    /// From now on the rules have another site.
    pub fn uses(&mut self, site: Arc<Site>) {
        self.site = Some(site);
        self.next = Duration::ZERO;
    }

    /// All that are closed, if the rules do not know it yet. Looks at once if the site is new, and
    /// after that whenever a minute begins. So it is right again after a minute at most if somebody
    /// has set the clock.
    pub fn news(&mut self, now: Now) -> Option<Vec<ScheduleId>> {
        if now.since_start < self.next {
            return None;
        }
        let into_minute = now.wall.as_millisecond().unsigned_abs() % MINUTE;
        let left = Duration::from_millis(MINUTE - into_minute);
        self.next = now.since_start.saturating_add(left);
        let closed = self.site.as_ref()?.closed_at(now.wall);
        if closed == self.closed {
            return None;
        }
        self.closed.clone_from(&closed);
        Some(closed)
    }
}

#[cfg(test)]
mod tests {
    use types::Timestamp;

    use super::*;
    use crate::test_support;

    /// A Monday in Brisbane, 90 seconds and a bit before the office opens at 08:30.
    const EARLY: &str = "2027-01-03T22:28:29.750Z";
    const CLOSED: [ScheduleId; 1] = [ScheduleId(1)];

    /// This long after `EARLY`, and the engine runs for ten seconds then.
    fn at(later: Duration) -> Now {
        Now {
            since_start: Duration::from_secs(10) + later,
            wall: EARLY.parse::<Timestamp>().unwrap() + later,
        }
    }

    fn hours() -> Hours {
        Hours::of(Some(Arc::new(test_support::site())))
    }

    #[test]
    fn the_rules_hear_of_it_when_the_hour_strikes_and_not_again() {
        let mut hours = hours();
        let news = (0..10 * 60 * 60).filter_map(|second| {
            let closed = hours.news(at(Duration::from_secs(second)))?;
            Some((second, closed))
        });
        let news: Vec<_> = news.collect();
        // From 08:30 to 17:00.
        let opens = 91;
        let closes = opens + (8 * 60 + 30) * 60;
        let expected = [(0, true), (opens, false), (closes, true)];
        let expected = expected.map(|(second, is_closed)| {
            let closed = CLOSED.into_iter().filter(|_| is_closed);
            (second, closed.collect())
        });
        assert_eq!(news, expected);
    }

    #[test]
    fn it_looks_when_a_minute_begins_and_at_once_if_the_site_is_new() {
        let mut hours = hours();
        assert_eq!(hours.news(at(Duration::ZERO)), Some(CLOSED.into()));
        assert_eq!(hours.next, at(Duration::from_millis(30_250)).since_start);
        // Nobody is told of a site twice, and this one is closed as well.
        hours.uses(Arc::new(test_support::site()));
        assert_eq!(hours.news(at(Duration::from_secs(1))), None);
        let mut without = test_support::site();
        without.schedules.clear();
        hours.uses(Arc::new(without));
        assert_eq!(hours.news(at(Duration::from_secs(2))), Some(vec![]));
        assert_eq!(hours.news(at(Duration::from_secs(60))), None);
    }

    #[test]
    fn a_clock_that_somebody_sets_is_right_after_a_minute() {
        let mut hours = hours();
        assert_eq!(hours.news(at(Duration::ZERO)), Some(CLOSED.into()));
        let set = |later: Duration, wall: Duration| Now {
            wall: at(wall).wall,
            ..at(later)
        };
        let noon = Duration::from_secs(3 * 60 * 60);
        let later = Duration::from_secs(31);
        assert_eq!(hours.news(set(later, noon + later)), Some(vec![]));
        let later = later + Duration::from_secs(60);
        assert_eq!(hours.news(set(later, Duration::ZERO)), Some(CLOSED.into()));
    }

    #[test]
    fn without_a_site_there_is_nothing_to_say_until_one_comes() {
        let mut hours = Hours::of(None);
        assert_eq!(hours.news(at(Duration::ZERO)), None);
        assert_eq!(hours.news(at(Duration::from_secs(60))), None);
        hours.uses(Arc::new(test_support::site()));
        assert_eq!(hours.news(at(Duration::from_secs(61))), Some(CLOSED.into()));
    }
}
