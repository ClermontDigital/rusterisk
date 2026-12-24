//! The thread that writes to the disk. Nobody else waits for a disk for longer than a moment, and
//! none of the threads that carry calls waits for it at all.
//!
//! A disk that hangs does not end the engine, so the watchdog does not look at this thread. The next
//! engine would hang at the same disk, and all calls would be over.

use std::{
    mem,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use link::Site;
use tokio::{sync::oneshot, time};
use types::{Now, Registration};

use crate::{
    files::{Files, reserve::Reserve},
    kept::Kept,
    world::Clock,
};

/// How long the server's thread waits for the disk. In that time, the server still hears that the
/// engine is alive.
const PATIENCE: Duration = Duration::from_secs(2);
/// After a panic. Something is wrong with this program then, and it must not go round in circles.
const REST: Duration = Duration::from_secs(1);

/// What this thread is asked for, in the order in which it is done. Of each kind there is only the
/// last one, so it cannot grow while the disk hangs.
#[derive(Default)]
struct Wanted {
    ends: bool,
    uses: Option<(Arc<Site>, oneshot::Sender<bool>)>,
    takes_back: bool,
    next: Option<Next>,
    phones: Option<(Now, Vec<Registration>)>,
}

/// What the other threads are about to use.
enum Next {
    New(Arc<Site>, oneshot::Sender<()>),
    Again(oneshot::Sender<Arc<Site>>),
}

impl Wanted {
    fn is_empty(&self) -> bool {
        let has_sites = self.uses.is_some() || self.takes_back || self.next.is_some();
        !self.ends && !has_sites && self.phones.is_none()
    }
}

/// What others can know without waiting.
#[derive(Clone, Default)]
pub struct Report {
    /// The last site that is on the disk.
    pub saved: Option<Arc<Site>>,
    /// The revision that was set aside.
    pub failed_with: Option<u64>,
    /// Whether it is time to ask for `try_again`.
    pub can_try: bool,
    /// The rule that the site in use breaks.
    pub breaks: Option<Box<str>>,
    /// It has no room for the reserve.
    pub is_full: bool,
}

#[derive(Default)]
struct State {
    wanted: Wanted,
    report: Report,
    /// Nobody can want anything any more.
    is_over: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    /// Nobody holds it while something is written.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What the other threads have of the disk.
#[derive(Clone)]
pub struct Disk {
    shared: Arc<Shared>,
    _open: Arc<Open>,
}

/// The last copy that goes ends the thread, also by a panic.
struct Open(Arc<Shared>);

impl Drop for Open {
    fn drop(&mut self) {
        self.0.state().is_over = true;
        self.0.changed.notify_all();
    }
}

impl Disk {
    /// The other threads are about to use this site, and the disk should know before they do.
    /// Afterwards, either `uses` or `take_back` has to follow.
    pub async fn announce(&self, site: Arc<Site>) {
        self.ask(|wanted, say| wanted.next = Some(Next::New(site, say)))
            .await;
    }

    /// A site that was left out and may work now. It is announced already.
    pub async fn try_again(&self) -> Option<Arc<Site>> {
        self.ask(|wanted, say| wanted.next = Some(Next::Again(say)))
            .await
    }

    /// The other threads did not take what was announced.
    pub fn take_back(&self) {
        self.want(|wanted| {
            wanted.next = None;
            wanted.takes_back = true;
        });
    }

    /// Says that all threads use this site now. Whether it is on the disk as well.
    pub async fn uses(&self, site: Arc<Site>) -> bool {
        let uses = |wanted: &mut Wanted, say| {
            // Too late for that.
            wanted.next = None;
            wanted.uses = Some((site, say));
        };
        self.ask(uses).await.unwrap_or_default()
    }

    /// Where the phones are now.
    pub fn phones(&self, now: Now, phones: Vec<Registration>) {
        self.want(|wanted| wanted.phones = Some((now, phones)));
    }

    /// Somebody has asked the engine to end.
    pub fn end(&self) {
        self.want(|wanted| wanted.ends = true);
    }

    fn want(&self, change: impl FnOnce(&mut Wanted)) {
        change(&mut self.shared.state().wanted);
        self.shared.changed.notify_all();
    }

    /// `None`: the disk takes too long, or there is no answer.
    async fn ask<T>(&self, ask: impl FnOnce(&mut Wanted, oneshot::Sender<T>)) -> Option<T> {
        let (say, answer) = oneshot::channel();
        self.want(|wanted| ask(wanted, say));
        time::timeout(PATIENCE, answer).await.ok()?.ok()
    }

    pub fn report(&self) -> Report {
        self.shared.state().report.clone()
    }
}

pub struct DiskThread<F> {
    files: F,
    kept: Kept<F>,
    reserve: Reserve,
    clock: Clock,
    shared: Arc<Shared>,
}

pub fn disk<F: Files>(kept: Kept<F>, clock: Clock) -> (Disk, DiskThread<F>) {
    let shared = Arc::new(Shared::default());
    let disk = Disk {
        shared: Arc::clone(&shared),
        _open: Arc::new(Open(Arc::clone(&shared))),
    };
    let thread = DiskThread {
        files: kept.files().clone(),
        kept,
        reserve: Reserve::default(),
        clock,
        shared,
    };
    thread.publish();
    (disk, thread)
}

impl<F: Files> DiskThread<F> {
    /// Ends when nobody can want anything any more, and everything that was wanted is done.
    pub fn run(mut self) {
        while let Some(wanted) = self.next() {
            let work = AssertUnwindSafe(|| self.work(wanted));
            // What it said is in the log already.
            if catch_unwind(work).is_err() {
                std::thread::sleep(REST);
            }
            self.publish();
        }
    }

    /// Waits until something is wanted or due. `None`: it is over.
    fn next(&self) -> Option<Wanted> {
        let due = self.reserve.next_due();
        let due = self.kept.next_due().map_or(due, |other| other.min(due));
        let is_idle = |state: &mut State| state.wanted.is_empty() && !state.is_over;
        let (state, changed) = (self.shared.state(), &self.shared.changed);
        let waited = changed.wait_timeout_while(state, self.clock.until(due), is_idle);
        let (mut state, waited) = waited.unwrap_or_else(PoisonError::into_inner);
        if state.wanted.is_empty() && !waited.timed_out() {
            return None;
        }
        Some(mem::take(&mut state.wanted))
    }

    fn work(&mut self, wanted: Wanted) {
        let now = self.clock.now().since_start;
        if wanted.ends {
            self.kept.end(now);
        }
        // Of all these, nobody listens any more if it took too long.
        if let Some((site, say)) = wanted.uses {
            self.kept.uses(now, site);
            self.publish();
            let _ = say.send(self.kept.saved().is_some());
        }
        if wanted.takes_back {
            self.kept.take_back(now);
        }
        match wanted.next {
            Some(Next::New(site, say)) => {
                self.kept.announce(site);
                let _ = say.send(());
            }
            Some(Next::Again(say)) => {
                let site = self.kept.try_again(now);
                if site.is_some_and(|site| say.send(site).is_err()) {
                    self.kept.take_back(now);
                }
            }
            None => {}
        }
        if let Some((now, phones)) = wanted.phones {
            self.kept.set_phones(now, phones);
        }
        let now = self.clock.now().since_start;
        self.kept.due(now);
        self.reserve.due(&self.files, now);
    }

    fn publish(&self) {
        let report = Report {
            saved: self.kept.saved().cloned(),
            failed_with: self.kept.failed_with(),
            can_try: self.kept.can_try(),
            breaks: self.kept.breaks().map(Into::into),
            is_full: self.reserve.is_missing(),
        };
        self.shared.state().report = report;
    }
}

#[cfg(test)]
mod tests;
