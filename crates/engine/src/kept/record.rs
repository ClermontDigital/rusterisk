//! What one start of the engine writes down for the next one, so that no site can make it fail for
//! ever.

use std::mem;

use serde::{Deserialize, Serialize};
use types::Timestamp;

use super::Place;
use crate::world::is_within_a_day;

/// So many failures in a row cost what the engine knows about its phones, and each further one costs
/// a site.
const FAILURES_WITH_ALL: u32 = 3;
/// So many failures are remembered. More often than that says no more.
const REMEMBERED: usize = 100;
/// There is room for two sites that were left out. More than that nobody could find any more.
const LEFT_OUT: usize = 4;

/// One site and no other. After a restore, the server can give the same revision to another one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Named {
    pub revision: u64,
    /// Of its file.
    pub sum: Box<str>,
}

/// What this start has to do without.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LeavesOut {
    #[default]
    Nothing,
    /// Where they are. They sign in again.
    ThePhones,
    /// The best site that is left.
    TheBest,
    /// All of them, because the engine fails while it reads them.
    Everything,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Trying {
    /// The server has just sent it.
    New(Named),
    /// It was left out, and maybe it works now.
    Again(Place),
}

/// A newer engine can say more in it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    /// The sum of the last site that was good.
    pub good: Option<Box<str>>,
    /// Which start of the machine this was. `None`: nobody knows.
    pub machine: Option<Box<str>>,
    pub release: Option<Box<str>>,
    /// The engine has not run for a minute with what it uses, and nobody has asked it to stop. If
    /// the next start finds this, the engine has failed.
    pub at_risk: bool,
    /// The same, however long it has run. A site that the engine fails with only after an hour is
    /// never set aside, and somebody has to hear of it.
    pub is_running: bool,
    /// When a start has found that the last one had failed, within the last day.
    pub failed_at: Vec<Timestamp>,
    /// It does not have a site yet.
    pub is_reading: bool,
    /// How often in a row it has failed in that minute.
    pub failures: u32,
    /// It fails while it reads. So it reads nothing but the site that gets another try, until a
    /// whole one has worked.
    pub reads_nothing: bool,
    /// The site that it was about to use.
    pub trying: Option<Trying>,
    /// The last site from the server that the engine has failed with.
    pub set_aside: Option<Named>,
    /// The sum of the last site that the server has sent after that one.
    pub came_after: Option<Box<str>>,
    /// The sums of the sites that no start begins with.
    pub left_out: Vec<Box<str>>,
    /// When the files go that were left out. `None`: they may still be of use.
    pub asides_go_at: Option<Timestamp>,
    /// It has already tried the whole ones again.
    pub has_tried: bool,
    /// And the small one.
    pub has_tried_small: bool,
}

fn differ(one: Option<&str>, other: Option<&str>) -> bool {
    one.zip(other).is_some_and(|(one, other)| one != other)
}

impl Record {
    /// The engine starts. If the machine has started again as well, nobody can say that the engine
    /// has failed. Most of the time it was the power. And nobody knows whether this release would
    /// fail as another one did.
    pub fn begin(&mut self, machine: Option<Box<str>>, release: &str, at: Timestamp) -> LeavesOut {
        let is_another = differ(self.release.as_deref(), Some(release));
        let had_no_power = differ(self.machine.as_deref(), machine.as_deref());
        let is_blameless = is_another || had_no_power;
        let has_failed = self.at_risk && !is_blameless;
        if mem::replace(&mut self.is_running, true) && !had_no_power {
            self.failed_at.push(at);
        }
        self.failed_at.retain(|one| is_within_a_day(*one, at));
        let too_many = self.failed_at.len().saturating_sub(REMEMBERED);
        self.failed_at.drain(..too_many);
        self.machine = machine;
        self.release = Some(release.into());
        self.at_risk = true;
        self.reads_nothing &= !is_blameless;
        let was_reading = mem::replace(&mut self.is_reading, true);
        if is_another {
            self.begin_anew();
        }
        let leaves_out = match self.trying.take() {
            Some(Trying::New(site)) => {
                if has_failed {
                    self.leave_out(&site.sum);
                    self.set_aside = Some(site);
                    self.came_after = None;
                }
                LeavesOut::Nothing
            }
            Some(Trying::Again(place)) => {
                // Now the next one, at once.
                let place = if has_failed {
                    place.next()
                } else {
                    Some(place)
                };
                self.trying = place.map(Trying::Again);
                LeavesOut::Nothing
            }
            None if has_failed => {
                self.failures = self.failures.saturating_add(1);
                self.reads_nothing |= self.failures > FAILURES_WITH_ALL && was_reading;
                match self.failures {
                    ..FAILURES_WITH_ALL => LeavesOut::Nothing,
                    FAILURES_WITH_ALL => LeavesOut::ThePhones,
                    _ => LeavesOut::TheBest,
                }
            }
            None => LeavesOut::Nothing,
        };
        if self.reads_nothing {
            LeavesOut::Everything
        } else {
            leaves_out
        }
    }

    /// What was set aside gets another try, unless the server has sent something since.
    fn begin_anew(&mut self) {
        self.failures = 0;
        self.has_tried = false;
        self.has_tried_small = false;
        let is_last = self.came_after.is_none();
        self.trying = is_last.then_some(Trying::Again(Place::Current));
    }

    pub fn is_left_out(&self, sum: &str) -> bool {
        self.left_out.iter().any(|it| **it == *sum)
    }

    fn leave_out(&mut self, sum: &str) {
        if !self.is_left_out(sum) {
            self.left_out.push(sum.into());
            let too_many = self.left_out.len().saturating_sub(LEFT_OUT);
            self.left_out.drain(..too_many);
        }
    }

    /// The engine has failed with this one again and again.
    pub fn set_aside(&mut self, site: Named) {
        self.leave_out(&site.sum);
        // The server knows only the last one that it has sent, and not what came before it.
        if self.set_aside.is_none() || self.came_after.as_ref() == Some(&site.sum) {
            self.set_aside = Some(site);
            self.came_after = None;
        }
    }

    /// This one gets another try. If it is not the last one that was set aside, there is no file of
    /// that one, for example because the engine had failed before it was saved. Then only the server
    /// can bring it, and it does so once nobody names it any more.
    pub fn tries(&mut self, sum: Option<&str>) {
        if self.set_aside.as_ref().map(|it| &*it.sum) != sum {
            self.set_aside = None;
            self.came_after = None;
        }
    }

    /// The server has sent this one. It begins anew, also if the engine has failed with it before.
    pub fn take(&mut self, sum: &str) {
        self.left_out.retain(|it| **it != *sum);
        self.came_after = self.set_aside.as_ref().map(|_| sum.into());
    }

    /// The engine has run for a minute with this one, which has phones.
    pub fn trust(&mut self, sum: &str) {
        self.reads_nothing = false;
        self.has_tried = false;
        self.has_tried_small = false;
        self.left_out.retain(|it| **it != *sum);
        let is_last = self.set_aside.as_ref().is_none_or(|it| *it.sum == *sum);
        if is_last || self.came_after.as_deref() == Some(sum) {
            self.set_aside = None;
            self.came_after = None;
            self.left_out.clear();
        }
    }
}
