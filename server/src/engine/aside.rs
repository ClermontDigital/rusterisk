//! A site with which the engine has failed at every start.
//!
//! The engine then uses another one, and says which one it has set aside. It never gets that one
//! again, or the calls that work now would end. It tries by itself whether it works after all.
//!
//! An engine whose disk takes nothing cannot write down which one that is. It only comes back with
//! an older site, and this server has to notice.

use std::time::SystemTime;

use tokio::time::Instant;

use super::{EngineTiming, Greeting, Worker};
use crate::db::DbError;

/// What the engine uses in the place of a site that it has set aside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InUse {
    /// The site before it, so phones work.
    Previous,
    /// Only what calls to emergency services need. No phone is signed in.
    EmergencyOnly,
}

impl InUse {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Previous => "previous",
            Self::EmergencyOnly => "emergency_only",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetAside {
    /// When this server found out.
    pub since: SystemTime,
    pub in_use: InUse,
    /// When the engine gets it again. `None`: the engine has set it aside itself, and tries by
    /// itself.
    pub again_at: Option<SystemTime>,
}

/// What the caretaker has had mail about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Told {
    Nothing,
    /// That a site was set aside. No removed phone was signed in then.
    TheEvent,
    /// Which removed phones are signed in as well.
    RemovedPhones,
}

/// How often the engine has come back without a site that it was given.
#[derive(Default)]
pub(super) struct Relapses {
    /// What the engine was given, and has not answered.
    asked: Option<u64>,
    /// What the engine has taken, and since when.
    taken: Option<(u64, Instant)>,
    revision: u64,
    in_a_row: u32,
    /// It does not get that revision before this.
    until: Option<Instant>,
}

impl Relapses {
    pub(super) fn gets(&mut self, revision: u64) {
        self.asked = Some(revision);
    }

    pub(super) fn refuses(&mut self) {
        self.asked = None;
    }

    pub(super) fn takes(&mut self, revision: u64) {
        self.asked = None;
        if self.taken.is_none_or(|(known, _)| known != revision) {
            self.taken = Some((revision, Instant::now()));
        }
    }

    pub(super) fn comes_back(&mut self, engine: &Greeting, timing: &EngineTiming) {
        let asked = self.asked.take().filter(|asked| engine.revision < *asked);
        let taken = self.taken.take_if(|(taken, _)| engine.revision < *taken);
        let (revision, since) = match (asked, taken) {
            (Some(revision), _) => (revision, None),
            (None, Some((revision, since))) => (revision, Some(since)),
            (None, None) => return,
        };
        let has_worked = since.is_some_and(|since| since.elapsed() >= timing.relapse_later);
        if self.revision != revision || has_worked {
            self.in_a_row = 0;
        }
        self.revision = revision;
        // Without any site there are no calls that could end, and phones wait to be let in.
        let is_empty = engine.database.is_none();
        if is_empty || engine.set_aside == Some(revision) {
            self.in_a_row = 0;
            self.until = None;
            return;
        }
        self.in_a_row = self.in_a_row.saturating_add(1);
        // Somebody may only have restarted it. If it has not answered, the connection may have ended
        // for a reason that has nothing to do with the site.
        let is_normal = if since.is_some() { 1 } else { 2 };
        let wait = match self.in_a_row.saturating_sub(is_normal) {
            0 => None,
            1 => Some(timing.relapse_first),
            _ => Some(timing.relapse_later),
        };
        self.until = wait.map(|wait| Instant::now() + wait);
    }

    /// Until when this one has to wait.
    pub(super) fn hold(&self, revision: u64) -> Option<Instant> {
        let until = self.until.filter(|_| self.revision == revision);
        until.filter(|until| *until > Instant::now())
    }
}

/// The caretaker may still need a mail about this site.
pub(super) struct Untold {
    revision: u64,
    shown: SetAside,
    told: Told,
}

impl Worker {
    pub(super) async fn is_set_aside(
        &mut self,
        revision: u64,
        in_use: InUse,
        until: Option<Instant>,
    ) {
        let known = self.db.set_aside(revision, in_use).await;
        let (since, told) = known.unwrap_or_else(|error| {
            self.complaints.add(&format!(
                "it could not be saved that a site was set aside: {error}"
            ));
            (SystemTime::now(), Told::Nothing)
        });
        let again_at = until.map(|until| SystemTime::now() + (until - Instant::now()));
        let shown = SetAside {
            since,
            in_use,
            again_at,
        };
        self.untold = Some(Untold {
            revision,
            shown,
            told,
        });
        self.settles = None;
        self.progress
            .send_modify(|progress| progress.set_aside = Some(shown));
    }

    /// Call this when the engine has said how it is.
    pub(super) async fn look_at_status(&mut self) {
        if self
            .settles
            .is_some_and(|settles| settles <= Instant::now())
        {
            // If it fails with the same one later, that is something new.
            match self.db.forget_set_aside().await {
                Ok(()) => self.settles = None,
                Err(error) => self
                    .complaints
                    .add(&format!("it could not be saved that a site works: {error}")),
            }
        }
        self.tell_caretaker().await;
    }

    /// The mail names the phones that should not work any more and are signed in. Few are at once
    /// when the engine has just started, so there is one more mail when the first of them comes
    /// later.
    async fn tell_caretaker(&mut self) {
        let Some(caretaker) = &self.settings.caretaker else {
            return;
        };
        let Some(untold) = self.untold.take() else {
            return;
        };
        let status = self.progress.borrow().status.clone();
        let phones = status.map(|(status, _)| status.phones).unwrap_or_default();
        let signed_in: Vec<_> = phones.into_iter().map(|phone| phone.device).collect();
        let told = async {
            let removed = self.db.removed_among(&signed_in).await?;
            let (told, letter) = match (untold.told, removed.is_empty()) {
                (Told::Nothing, true) => {
                    (Told::TheEvent, caretaker.site_set_aside(untold.shown, &[]))
                }
                (Told::Nothing, false) => (
                    Told::RemovedPhones,
                    caretaker.site_set_aside(untold.shown, &removed),
                ),
                (Told::TheEvent, false) => (Told::RemovedPhones, caretaker.phones_back(&removed)),
                (told, _) => return Ok(told),
            };
            let (revision, to) = (untold.revision, &caretaker.address);
            let is_told = self.db.tell_set_aside(revision, told, to, &letter).await?;
            // If not, it is tried again the next time.
            Ok::<_, DbError>(if is_told { told } else { untold.told })
        };
        let told = told.await.unwrap_or_else(|error| {
            self.complaints
                .add(&format!("a warning could not be mailed: {error}"));
            untold.told
        });
        self.untold = (told != Told::RemovedPhones).then_some(Untold { told, ..untold });
    }
}
