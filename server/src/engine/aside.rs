//! A site with which the engine has failed at every start.
//!
//! The engine then uses another one, and says which one it has set aside. It never gets that one
//! again, or the calls that work now would end. It tries by itself whether it works after all.

use std::time::SystemTime;

use tokio::time::Instant;

use super::Worker;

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
}

/// The caretaker has no mail yet about this site.
pub(super) struct Untold {
    revision: u64,
    shown: SetAside,
}

impl Worker {
    pub(super) async fn is_set_aside(&mut self, revision: u64, in_use: InUse) {
        let known = self.db.set_aside(revision, in_use).await;
        let (since, is_told) = known.unwrap_or_else(|error| {
            self.complaints.add(&format!(
                "it could not be saved that a site was set aside: {error}"
            ));
            (SystemTime::now(), false)
        });
        let shown = SetAside { since, in_use };
        self.untold = (!is_told).then_some(Untold { revision, shown });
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

    /// The mail names the phones that should not work any more and are signed in.
    async fn tell_caretaker(&mut self) {
        let Some(caretaker) = &self.settings.caretaker else {
            return;
        };
        let Some(untold) = self.untold.take() else {
            return;
        };
        let status = self.progress.borrow().status.clone();
        let signed_in = status.map(|status| status.registered).unwrap_or_default();
        let told = async {
            let removed = self.db.removed_among(&signed_in).await?;
            let letter = caretaker.site_set_aside(untold.shown, &removed);
            let to = &caretaker.address;
            self.db.tell_set_aside(untold.revision, to, &letter).await
        };
        if let Err(error) = told.await {
            self.complaints
                .add(&format!("a warning could not be mailed: {error}"));
            self.untold = Some(untold);
        }
    }
}
