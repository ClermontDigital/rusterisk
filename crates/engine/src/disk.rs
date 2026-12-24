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

use crate::{files::Files, kept::Kept, world::Clock};

/// How long the server's thread waits for the disk. In that time, the server still hears that the
/// engine is alive.
const PATIENCE: Duration = Duration::from_secs(2);
/// After a panic. Something is wrong with this program then, and it must not go round in circles.
const REST: Duration = Duration::from_secs(1);

/// What this thread is asked for. Of each kind there is only the last one, so it cannot grow while
/// the disk hangs.
#[derive(Default)]
struct Wanted {
    uses: Option<(Arc<Site>, oneshot::Sender<bool>)>,
}

impl Wanted {
    fn is_empty(&self) -> bool {
        self.uses.is_none()
    }
}

/// What others can know without waiting.
#[derive(Clone, Default)]
pub struct Report {
    /// The last site that is on the disk.
    pub saved: Option<Arc<Site>>,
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
    /// Says that all threads use this site now. Whether it is on the disk as well.
    pub async fn uses(&self, site: Arc<Site>) -> bool {
        let (say, is_saved) = oneshot::channel();
        self.shared.state().wanted.uses = Some((site, say));
        self.shared.changed.notify_all();
        let is_saved = time::timeout(PATIENCE, is_saved).await;
        is_saved.is_ok_and(|is_saved| is_saved.unwrap_or_default())
    }

    pub fn report(&self) -> Report {
        self.shared.state().report.clone()
    }
}

pub struct DiskThread<F> {
    kept: Kept<F>,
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
        kept,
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
        let due = self.kept.next_due().map(|due| self.clock.until(due));
        let is_idle = |state: &mut State| state.wanted.is_empty() && !state.is_over;
        let (state, changed) = (self.shared.state(), &self.shared.changed);
        let waited = changed.wait_timeout_while(state, due.unwrap_or(Duration::MAX), is_idle);
        let (mut state, waited) = waited.unwrap_or_else(PoisonError::into_inner);
        if state.wanted.is_empty() && !waited.timed_out() {
            return None;
        }
        Some(mem::take(&mut state.wanted))
    }

    fn work(&mut self, wanted: Wanted) {
        if let Some((site, say)) = wanted.uses {
            self.kept.uses(self.clock.now().since_start, site);
            self.publish();
            // Nobody listens any more if it took too long.
            let _ = say.send(self.kept.saved().is_some());
        }
        self.kept.due(self.clock.now().since_start);
    }

    fn publish(&self) {
        let saved = self.kept.saved().cloned();
        self.shared.state().report = Report { saved };
    }
}

#[cfg(test)]
mod tests;
