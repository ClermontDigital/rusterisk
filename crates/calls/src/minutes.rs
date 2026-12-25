//! How many minutes to the outside were used up in the last 24 hours, and out of whose share.
//!
//! The owner of the office pays for them, also for those of somebody who has broken in. So they
//! count while a call is up, each as it begins, and not only at the end of the call: otherwise
//! nobody would notice before hours were over. The clock is the one that nobody can set.

use std::{
    collections::{BTreeMap, VecDeque},
    mem,
    net::IpAddr,
    time::Duration,
};

use link::{Budget, Site};
use types::{
    Dialled, LegId, TrunkId,
    limits::{LEAST_MINUTES, MINUTES_COUNT_FOR, MINUTES_TOGETHER, SPENT_FAR_TOO_MUCH, SPENT_STEPS},
};

use crate::Settings;

const MINUTE: Duration = Duration::from_secs(60);
const PERCENT: u64 = 100;

/// Some of the minutes that are used up, for the next engine. They belong to the engine and not to a
/// site, so nobody begins them anew with another database or another line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsedUp {
    /// For how long they still count.
    pub left: Duration,
    pub minutes: Vec<(Budget, u32)>,
}

/// What there is to see of the lines, for whoever looks after the office.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OnLines {
    /// Within the last 24 hours. Those overseas are in both.
    pub minutes: u32,
    pub overseas_minutes: u32,
    pub lines: Vec<OnLine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnLine {
    pub trunk: TrunkId,
    /// Those that are there now, also calls for help.
    pub calls: usize,
    pub minutes: u32,
    /// The last numbers that somebody has called there and that are none of the site.
    pub unknown: Vec<Dialled>,
    /// The last addresses where the line wants its sound and that are in none of its networks.
    pub unlisted: Vec<IpAddr>,
}

#[derive(Debug, Default)]
pub struct Minutes {
    /// What was used up within some minutes, the first to go first, and until when it counts. All
    /// of it goes when the last of them is a day old, so that not each call needs a place here.
    parts: VecDeque<(Duration, BTreeMap<Budget, u32>)>,
    /// The sum of all of them.
    used: BTreeMap<Budget, u32>,
    /// Those who talk to somebody outside.
    talks: BTreeMap<LegId, Talk>,
    /// The last step that somebody was told of.
    told: BTreeMap<Budget, u8>,
    /// Whether the disk does not have all of it.
    has_new: bool,
}

#[derive(Debug)]
struct Talk {
    budgets: Vec<Budget>,
    /// When the next minute begins.
    next: Duration,
}

/// How many minutes there can be in 24 hours. The engine has a limit of its own for the whole site
/// and for calls overseas, whatever the site says.
pub fn limit(site: &Site, settings: &Settings, budget: &Budget) -> u32 {
    let of_all = |says: fn(&link::Spending) -> u32| site.spending.as_ref().map_or(0, says);
    match budget {
        Budget::Site => of_all(|it| it.minutes_a_day).min(settings.most_minutes),
        Budget::Overseas => {
            of_all(|it| it.overseas_minutes_a_day).min(settings.most_overseas_minutes)
        }
        Budget::Line(trunk) => {
            let mut lines = site.trunks.iter();
            let line = lines.find(|line| line.id == *trunk);
            line.map_or(0, |line| line.minutes_a_day)
        }
        Budget::Extension(id) => {
            let mut extensions = site.extensions.iter();
            let extension = extensions.find(|it| it.id == *id);
            let own = extension.map(|it| it.minutes_a_day);
            own.map_or(0, |own| {
                own.unwrap_or_else(|| of_all(|it| it.extension_minutes_a_day))
            })
        }
        Budget::Diversion(_) => of_all(|it| it.extension_minutes_a_day),
    }
}

impl Minutes {
    pub fn used(&self, budget: &Budget) -> u32 {
        self.used.get(budget).copied().unwrap_or(0)
    }

    /// Whether one more call fits into it.
    pub fn has_some(&self, site: &Site, settings: &Settings, budget: &Budget) -> bool {
        self.used(budget) < limit(site, settings, budget)
    }

    /// Somebody outside has answered. The first minutes count at once, however short the call is.
    pub fn begins(&mut self, now: Duration, leg: LegId, budgets: &[Budget]) {
        if budgets.is_empty() || self.talks.contains_key(&leg) {
            return;
        }
        self.add(now, budgets, LEAST_MINUTES);
        let talk = Talk {
            budgets: budgets.to_vec(),
            next: now.saturating_add(MINUTE.saturating_mul(LEAST_MINUTES)),
        };
        self.talks.insert(leg, talk);
    }

    pub fn ends(&mut self, leg: LegId) {
        self.talks.remove(&leg);
    }

    /// When the next minute of a call begins.
    pub fn next_due(&self) -> Option<Duration> {
        self.talks.values().map(|talk| talk.next).min()
    }

    /// Counts the minutes that have begun.
    pub fn due(&mut self, now: Duration) {
        let mut begun = Vec::new();
        for talk in self.talks.values_mut() {
            let mut minutes = 0u32;
            while talk.next <= now {
                minutes = minutes.saturating_add(1);
                talk.next = talk.next.saturating_add(MINUTE);
            }
            if minutes > 0 {
                begun.push((talk.budgets.clone(), minutes));
            }
        }
        for (budgets, minutes) in begun {
            self.add(now, &budgets, minutes);
        }
    }

    /// What was used up more than a day ago does not count any more.
    pub fn forget(&mut self, now: Duration) {
        while self.parts.front().is_some_and(|(until, _)| *until <= now) {
            for (budget, minutes) in self
                .parts
                .pop_front()
                .into_iter()
                .flat_map(|(_, part)| part)
            {
                if let Some(used) = self.used.get_mut(&budget) {
                    *used = used.saturating_sub(minutes);
                }
            }
        }
        self.used.retain(|_, used| *used > 0);
    }

    fn add(&mut self, now: Duration, budgets: &[Budget], minutes: u32) {
        self.forget(now);
        let day = now.saturating_add(MINUTES_COUNT_FOR);
        if self.parts.back().is_none_or(|(until, _)| *until <= day) {
            let until = day.saturating_add(MINUTES_TOGETHER);
            self.parts.push_back((until, BTreeMap::new()));
        }
        let Some((_, part)) = self.parts.back_mut() else {
            return;
        };
        for budget in budgets {
            for table in [&mut *part, &mut self.used] {
                count(table, budget, minutes);
            }
        }
        self.has_new = true;
    }

    /// All that the next engine has to know, if it is more than when somebody last asked.
    pub fn for_the_disk(&mut self, now: Duration) -> Option<Vec<UsedUp>> {
        if !mem::take(&mut self.has_new) {
            return None;
        }
        self.forget(now);
        let parts = self.parts.iter().map(|(until, part)| UsedUp {
            left: until.saturating_sub(now),
            minutes: part
                .iter()
                .map(|(what, used)| (what.clone(), *used))
                .collect(),
        });
        Some(parts.collect())
    }

    /// What an earlier engine has used up counts as well as what this one has.
    pub fn go_on(&mut self, now: Duration, earlier: Vec<UsedUp>) {
        for UsedUp { left, minutes } in earlier {
            let mut part = BTreeMap::new();
            for (budget, minutes) in minutes {
                for table in [&mut part, &mut self.used] {
                    count(table, &budget, minutes);
                }
            }
            // Nothing counts for longer than what begins now.
            let left = left.min(MINUTES_COUNT_FOR + MINUTES_TOGETHER);
            let until = now.saturating_add(left);
            let at = self.parts.partition_point(|(other, _)| *other <= until);
            self.parts.insert(at, (until, part));
            self.has_new = true;
        }
        self.forget(now);
    }

    /// The budgets of which so many percent are used up that somebody has to be told, each time
    /// once. If one has fallen below a step since, it is told again.
    pub fn news(&mut self, site: &Site, settings: &Settings) -> Vec<(Budget, u8)> {
        let mut news = Vec::new();
        self.told.retain(|budget, _| self.used.contains_key(budget));
        for (budget, used) in &self.used {
            let step = step(*used, limit(site, settings, budget));
            let told = self.told.entry(budget.clone()).or_default();
            if step > *told {
                news.push((budget.clone(), step));
            }
            *told = step;
        }
        news
    }

    /// Calls overseas whose share is used up by far, so that they end.
    pub fn too_long(&self, site: &Site, settings: &Settings) -> Vec<LegId> {
        let is_over = |budget: &Budget| {
            step(self.used(budget), limit(site, settings, budget)) >= SPENT_FAR_TOO_MUCH
        };
        let talks = self.talks.iter().filter(|(_, talk)| {
            talk.budgets.contains(&Budget::Overseas) && talk.budgets.iter().any(is_over)
        });
        talks.map(|(leg, _)| *leg).collect()
    }
}

fn count(table: &mut BTreeMap<Budget, u32>, budget: &Budget, minutes: u32) {
    let used = table.entry(budget.clone()).or_default();
    *used = used.saturating_add(minutes);
}

/// The last step that is reached, or 0.
fn step(used: u32, limit: u32) -> u8 {
    let is_reached = |step: u8| u64::from(used) * PERCENT >= u64::from(limit) * u64::from(step);
    let mut steps = SPENT_STEPS.into_iter().rev();
    steps.find(|step| is_reached(*step)).unwrap_or(0)
}

#[cfg(test)]
mod tests;
