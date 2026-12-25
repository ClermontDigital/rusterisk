//! How many minutes to the outside were used up in the last 24 hours, and out of whose share.
//!
//! The owner of the office pays for them, also for those of somebody who has broken in. So they
//! count while a call is up, each as it begins, and not only at the end of the call: otherwise
//! nobody would notice before hours were over. The clock is the one that nobody can set.

use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

use link::{Budget, Site};
use types::{
    LegId,
    limits::{LEAST_MINUTES, MINUTES_COUNT_FOR, MINUTES_TOGETHER, SPENT_FAR_TOO_MUCH, SPENT_STEPS},
};

use crate::Settings;

const MINUTE: Duration = Duration::from_secs(60);
const PERCENT: u64 = 100;

#[derive(Debug, Default)]
pub struct Minutes {
    /// What was used up within some minutes, the oldest first, and when those began. Together they
    /// go when the last of them is a day old, so that not each call needs a place here.
    parts: VecDeque<(Duration, BTreeMap<Budget, u32>)>,
    /// The sum of all of them.
    used: BTreeMap<Budget, u32>,
    /// Those who talk to somebody outside.
    talks: BTreeMap<LegId, Talk>,
    /// The last step that somebody was told of.
    told: BTreeMap<Budget, u8>,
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
        let is_old =
            |begun: Duration| begun.saturating_add(MINUTES_TOGETHER + MINUTES_COUNT_FOR) <= now;
        while self.parts.front().is_some_and(|(begun, _)| is_old(*begun)) {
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
        let is_new = self
            .parts
            .back()
            .is_none_or(|(begun, _)| begun.saturating_add(MINUTES_TOGETHER) <= now);
        if is_new {
            self.parts.push_back((now, BTreeMap::new()));
        }
        let Some((_, part)) = self.parts.back_mut() else {
            return;
        };
        for budget in budgets {
            for table in [&mut *part, &mut self.used] {
                let used = table.entry(budget.clone()).or_default();
                *used = used.saturating_add(minutes);
            }
        }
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

/// The last step that is reached, or 0.
fn step(used: u32, limit: u32) -> u8 {
    let is_reached = |step: u8| u64::from(used) * PERCENT >= u64::from(limit) * u64::from(step);
    let mut steps = SPENT_STEPS.into_iter().rev();
    steps.find(|step| is_reached(*step)).unwrap_or(0)
}

#[cfg(test)]
mod tests;
