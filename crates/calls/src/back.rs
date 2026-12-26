//! Who rings when emergency services call back.
//!
//! They call the number that our call has shown. For a day, whoever calls that number may be them, so
//! the phone that dialled rings, whatever the site says about the number.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use link::{Entry, Tried};
use types::{
    Caller, DeviceId, FullNumber, Timestamp, TrunkId,
    limits::{CALL_BACK_FIRST, CALL_BACK_WITHIN, DEVICES_KEPT_PER_LINE},
};

use crate::record::Earlier;

/// The lines on which somebody has called for help.
#[derive(Debug, Default)]
pub struct CalledForHelp(BTreeMap<TrunkId, Line>);

#[derive(Debug)]
struct Line {
    /// The number that they have.
    shown: FullNumber,
    /// When the last of these calls is no reason any more, whoever has made it.
    until: Duration,
    /// The same for each phone, the oldest one first. Of a phone that has not signed in, nobody
    /// knows which one it is.
    phones: Vec<(Duration, DeviceId)>,
}

/// Somebody calls who may be from emergency services.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Back {
    /// Whoever has dialled last comes first.
    pub phones: Vec<DeviceId>,
    /// The line that they have dialled on.
    pub trunk: TrunkId,
    /// So long after a call for help, this one is the last that gives way to the next.
    pub first_until: Duration,
}

impl CalledForHelp {
    /// A call for help has gone out on a line, so long ago.
    pub fn hears(&mut self, now: Duration, ago: Duration, by: &Caller, tried: &Tried) {
        let left = CALL_BACK_WITHIN.saturating_sub(ago);
        if left.is_zero() {
            return;
        }
        let until = now.saturating_add(left);
        let new = || Line {
            shown: tried.shown.clone(),
            until,
            phones: Vec::new(),
        };
        let line = self.0.entry(tried.trunk).or_insert_with(new);
        if line.shown != tried.shown {
            *line = new();
        }
        line.until = line.until.max(until);
        let Caller::Device(phone) = by else {
            return;
        };
        let before = line.phones.iter().find(|(_, it)| it == phone);
        let until = before.map_or(until, |(before, _)| until.max(*before));
        line.phones.retain(|(_, it)| it != phone);
        let place = line.phones.partition_point(|(it, _)| *it <= until);
        line.phones.insert(place, (until, phone.clone()));
        if line.phones.len() > DEVICES_KEPT_PER_LINE {
            line.phones.remove(0);
        }
    }

    /// Whether a call to this number may be one of theirs.
    pub fn who(&self, now: Duration, number: &str) -> Option<Back> {
        let mut lines = self.0.iter();
        let (trunk, line) =
            lines.find(|(_, line)| line.shown.as_str() == number && line.until > now)?;
        let phones = line.phones.iter().rev().filter(|(until, _)| *until > now);
        Some(Back {
            phones: phones.map(|(_, phone)| phone.clone()).collect(),
            trunk: *trunk,
            first_until: line.first_until(),
        })
    }

    /// The numbers that somebody has just called for help with.
    pub fn numbers(&self, now: Duration) -> Vec<FullNumber> {
        let lines = self.0.values().filter(|line| line.first_until() > now);
        lines.map(|line| line.shown.clone()).collect()
    }

    /// The same from before the start.
    pub fn remember(&mut self, now: Duration, wall: Timestamp, entries: &[Earlier]) {
        for Earlier { at, entry, .. } in entries {
            if let Entry::Emergency {
                by,
                tried: Some(tried),
                waited,
                ..
            } = entry
            {
                // Somebody may have set the clock back since.
                let age = Duration::try_from(wall.duration_since(*at)).unwrap_or_default();
                let waited = Duration::from_secs((*waited).into());
                self.hears(now, age.saturating_add(waited), by, tried);
            }
        }
    }

    pub fn keep_only(&mut self, lines: &BTreeSet<TrunkId>, phones: &BTreeSet<&DeviceId>) {
        self.0.retain(|line, _| lines.contains(line));
        for line in self.0.values_mut() {
            line.phones.retain(|(_, phone)| phones.contains(phone));
        }
    }
}

impl Line {
    fn first_until(&self) -> Duration {
        let rest = CALL_BACK_WITHIN.saturating_sub(CALL_BACK_FIRST);
        self.until.saturating_sub(rest)
    }
}

#[cfg(test)]
mod tests {
    use types::WayIn;

    use super::*;

    const NOW: Duration = Duration::from_secs(1000);
    const HOUR: Duration = Duration::from_secs(60 * 60);
    const STRANGER: Caller = Caller::Stranger(WayIn::LocalNetwork);

    fn phone(n: usize) -> DeviceId {
        DeviceId::parse(&format!("d{n:016}")).unwrap()
    }

    fn device(n: usize) -> Caller {
        Caller::Device(phone(n))
    }

    fn number(line: u32) -> FullNumber {
        FullNumber::parse(&format!("+617333344{line:02}")).unwrap()
    }

    fn on(line: u32) -> Tried {
        Tried {
            trunk: TrunkId(line),
            shown: number(line),
        }
    }

    fn who(dialled: &CalledForHelp, now: Duration, line: u32) -> Option<Vec<DeviceId>> {
        dialled.who(now, number(line).as_str()).map(|it| it.phones)
    }

    /// Each phone has one place, and the newest ones stay.
    #[test]
    fn whoever_has_dialled_last_comes_first() {
        let mut dialled = CalledForHelp::default();
        for n in 0..40 {
            dialled.hears(NOW, Duration::ZERO, &device(n), &on(1));
        }
        let newest = |numbers: Vec<usize>| Some(numbers.into_iter().map(phone).collect());
        assert_eq!(who(&dialled, NOW, 1), newest((8..40).rev().collect()));
        for _ in 0..1000 {
            dialled.hears(NOW, Duration::ZERO, &device(10), &on(1));
        }
        let mut expected: Vec<_> = (8..40).rev().filter(|n| *n != 10).collect();
        expected.insert(0, 10);
        assert_eq!(who(&dialled, NOW, 1), newest(expected.clone()));

        // Nobody knows which phone this is. It only makes the time begin anew.
        let later = NOW + HOUR;
        dialled.hears(later, Duration::ZERO, &STRANGER, &on(1));
        assert_eq!(who(&dialled, later, 1), newest(expected));
        assert_eq!(who(&dialled, NOW + 24 * HOUR, 1), Some(Vec::new()));
        assert_eq!(who(&dialled, later + 24 * HOUR, 1), None);

        // Only on the line whose number is called.
        assert_eq!(who(&dialled, NOW, 2), None);
    }

    /// After a start, the journal says what was before.
    #[test]
    fn what_was_before_the_start_has_the_time_that_is_left() {
        let mut dialled = CalledForHelp::default();
        for (n, hours) in [(1, 25), (2, 24), (3, 20), (4, 2)] {
            dialled.hears(NOW, hours * HOUR, &device(n), &on(1));
        }
        assert_eq!(who(&dialled, NOW, 1), Some(vec![phone(4), phone(3)]));
        assert_eq!(who(&dialled, NOW + 4 * HOUR, 1), Some(vec![phone(4)]));
        assert_eq!(who(&dialled, NOW + 22 * HOUR, 1), None);
        // An older one that comes later stays behind the newer ones.
        dialled.hears(NOW, Duration::ZERO, &device(5), &on(1));
        dialled.hears(NOW, 3 * HOUR, &device(6), &on(1));
        dialled.hears(NOW, 3 * HOUR, &device(5), &on(1));
        let expected = [5, 4, 6, 3].map(phone).into();
        assert_eq!(who(&dialled, NOW, 1), Some(expected));
    }

    #[test]
    fn for_an_hour_it_is_one_of_the_first() {
        let mut dialled = CalledForHelp::default();
        let first_until = |dialled: &CalledForHelp| {
            let back = dialled.who(NOW, number(1).as_str()).unwrap();
            (back.trunk, back.first_until)
        };
        dialled.hears(NOW, HOUR / 4, &device(1), &on(1));
        let end = NOW + HOUR * 3 / 4;
        assert_eq!(first_until(&dialled), (TrunkId(1), end));
        assert_eq!(dialled.numbers(end - HOUR / 60), [number(1)]);
        assert_eq!(dialled.numbers(end), []);
        // An older one changes nothing.
        dialled.hears(NOW, HOUR * 2, &device(2), &on(1));
        dialled.hears(NOW, HOUR * 2, &device(2), &on(2));
        assert_eq!(first_until(&dialled), (TrunkId(1), end));
        assert_eq!(dialled.numbers(NOW), [number(1)]);
    }

    #[test]
    fn what_has_gone_gives_its_place_back() {
        let mut dialled = CalledForHelp::default();
        for n in 0..40 {
            for line in [1, 2] {
                dialled.hears(NOW, Duration::ZERO, &device(n), &on(line));
            }
            let phones = [phone(n)];
            dialled.keep_only(&[TrunkId(1)].into(), &phones.iter().collect());
            assert_eq!(who(&dialled, NOW, 1), Some(vec![phone(n)]));
            assert_eq!(who(&dialled, NOW, 2), None);
        }
        // Another number is on the line now, and nobody has called for help with that before.
        let shown = number(7);
        let trunk = TrunkId(1);
        dialled.hears(NOW, Duration::ZERO, &device(1), &Tried { trunk, shown });
        assert_eq!(who(&dialled, NOW, 1), None);
        assert_eq!(who(&dialled, NOW, 7), Some(vec![phone(1)]));
    }
}
