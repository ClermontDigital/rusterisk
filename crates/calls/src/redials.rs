//! Who hangs up on emergency services and dials again, and again.
//!
//! Once somebody has hung up on six calls within a minute that a line had, the next one waits for
//! 2 seconds before it goes out. It is always the same time and never a refusal. Each call that was
//! hung up makes the next one wait only once, so dialling again never makes the wait longer.
//!
//! A call that every line has refused, one that has heard that there is no line, and one that has
//! broken are nobody's doing, and do not count as hung up. But nobody dials 20 times within a minute
//! by hand, and a provider that gets so many calls can shut out the line for everybody. So after
//! that, each further one waits for the same time, whatever became of the others.

use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

use types::limits::{
    CALLS_WITHOUT_A_WAIT, HUNG_UP, HUNG_UP_OF_STRANGERS, HUNG_UP_WAIT, HUNG_UP_WITHIN,
};

use crate::record::Whose;

/// All strangers who come in by one way together are the one of them without a place of its own.
/// Nothing in here is older than a minute, and after a start it is empty.
///
/// It has no limit of its own. `Crowd::whose` says who somebody is, and names only as many as have
/// a place there: `DEVICES`, each of them twice, and `STRANGERS_COUNTED` of each way in. With the
/// two for all others, that is about 4,000.
#[derive(Debug, Default)]
pub struct Redials(BTreeMap<Whose, Dials>);

#[derive(Debug, Default)]
struct Dials {
    /// When a call was hung up, the oldest first.
    hung_up: VecDeque<Duration>,
    /// When a call has come, the oldest first, in whole seconds. More would need more room.
    came: VecDeque<u32>,
    /// When one of their calls has begun to wait last.
    waits_since: Option<Duration>,
}

impl Redials {
    /// When a call that comes now goes out. To be asked once for each call, and not again when its
    /// wait is over.
    pub fn goes_out(&mut self, now: Duration, whose: &Whose) -> Duration {
        self.forget(now);
        let is_full = counts(whose).any(|who| self.is_full(&who));
        let dials = self.0.entry(whose.clone()).or_default();
        let is_often = dials.came.len() >= CALLS_WITHOUT_A_WAIT;
        if is_often {
            dials.came.pop_front();
        }
        dials.came.push_back(seconds(now));
        if !is_full && !is_often {
            return now;
        }
        let last = dials.hung_up.back().copied();
        let until = |since: Duration| since.saturating_add(HUNG_UP_WAIT);
        // During a wait, a new call takes over what is left of it. After that, they have waited for
        // all that they had hung up on before, but not for having dialled so often.
        let has_waited = |since: Duration| !is_often && last <= Some(since);
        let is_enough = |since: &Duration| until(*since) > now || has_waited(*since);
        let since = dials.waits_since.filter(is_enough).unwrap_or(now);
        dials.waits_since = Some(since);
        until(since).max(now)
    }

    /// The caller has hung up while a line had the call and nobody had answered.
    pub fn hung_up(&mut self, now: Duration, whose: &Whose) {
        self.forget(now);
        for who in counts(whose) {
            let most = most(&who);
            let dials = self.0.entry(who).or_default();
            if dials.hung_up.len() >= most {
                dials.hung_up.pop_front();
            }
            dials.hung_up.push_back(now);
        }
    }

    /// Somebody has answered a call of theirs, so whatever they had hung up on before does not count
    /// any more.
    pub fn answered(&mut self, whose: &Whose) {
        for who in counts(whose) {
            if let Some(dials) = self.0.get_mut(&who) {
                dials.hung_up.clear();
                dials.waits_since = None;
            }
        }
    }

    fn is_full(&self, who: &Whose) -> bool {
        let dials = self.0.get(who);
        dials.is_some_and(|dials| dials.hung_up.len() >= most(who))
    }

    fn forget(&mut self, now: Duration) {
        let is_recent = |at: &Duration| now < at.saturating_add(HUNG_UP_WITHIN);
        let is_new = |at: &u32| seconds(now) < at.saturating_add(seconds(HUNG_UP_WITHIN));
        self.0.retain(|_, dials| {
            dials.hung_up.retain(is_recent);
            dials.came.retain(is_new);
            dials.waits_since = dials.waits_since.filter(is_recent);
            !dials.hung_up.is_empty() || !dials.came.is_empty() || dials.waits_since.is_some()
        });
    }
}

fn seconds(time: Duration) -> u32 {
    u32::try_from(time.as_secs()).unwrap_or(u32::MAX)
}

/// With whom a call counts: with those of the same caller, and that of a stranger also with all who
/// come in the same way.
fn counts(whose: &Whose) -> impl Iterator<Item = Whose> {
    let all = match whose {
        Whose::Local(Some(_)) => Some(Whose::Local(None)),
        Whose::OverTls(Some(_)) => Some(Whose::OverTls(None)),
        Whose::Here(_) | Whose::Elsewhere(_) | Whose::Local(None) | Whose::OverTls(None) => None,
    };
    [Some(whose.clone()), all].into_iter().flatten()
}

/// After how many calls the next one waits.
fn most(who: &Whose) -> usize {
    match who {
        Whose::Local(None) | Whose::OverTls(None) => HUNG_UP_OF_STRANGERS,
        Whose::Here(_) | Whose::Elsewhere(_) | Whose::Local(Some(_)) | Whose::OverTls(Some(_)) => {
            HUNG_UP
        }
    }
}

#[cfg(test)]
mod tests;
