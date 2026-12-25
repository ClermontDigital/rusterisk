//! The thread that writes to the disk. Nobody else waits for a disk for longer than a moment, and
//! none of the threads that carry calls waits for it at all.
//!
//! A disk that hangs does not end the engine, so the watchdog does not look at this thread. The next
//! engine would hang at the same disk, and all calls would be over.

use std::{
    mem,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use calls::UsedUp;
use link::{Entry, Renumbered, Site};
use tokio::{sync::oneshot, time};
use tracing::info;
use types::{Now, Timestamp};

use crate::{
    files::{Files, InUse, reserve::Reserve},
    journal::{Book, Past, shelf::Shelf},
    kept::{Chosen, Kept, Machine, Places, minutes},
    world::{self, Clock, SystemRandom},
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
    uses: Option<(Chosen, oneshot::Sender<bool>)>,
    takes_back: bool,
    next: Option<Next>,
    phones: Option<(Now, Places)>,
    minutes: Option<(Now, Vec<UsedUp>)>,
    /// It has something for the disk.
    journal: Option<Arc<Mutex<Book>>>,
}

/// What the other threads are about to use.
enum Next {
    New(Chosen, oneshot::Sender<()>),
    Again(oneshot::Sender<Chosen>),
}

impl Wanted {
    fn is_empty(&self) -> bool {
        let has_sites = self.uses.is_some() || self.takes_back || self.next.is_some();
        let has_more = self.phones.is_some() || self.minutes.is_some() || self.journal.is_some();
        !self.ends && !has_sites && !has_more
    }
}

/// What others can know without waiting.
#[derive(Clone, Default)]
pub struct Report {
    /// The engine knows what the last one has left.
    pub has_read: bool,
    /// The last site that is on the disk.
    pub saved: Option<Arc<Site>>,
    /// The revision that was set aside.
    pub failed_with: Option<u64>,
    /// Whether it is time to ask for `try_again`.
    pub can_try: bool,
    /// The rule that the site in use breaks.
    pub breaks: Option<Box<str>>,
    /// Who has another number in it than before.
    pub renumbered: Arc<[Renumbered]>,
    /// When the engine has failed. Some of it can be long ago.
    pub failed_at: Vec<Timestamp>,
    /// It has failed while it was reading, so it reads as little as it can.
    pub reads_nothing: bool,
    /// It has no room for the reserve.
    pub is_full: bool,
    /// Something is not on it that should be there.
    pub is_behind: bool,
    /// It has not answered for longer than anyone waits for it.
    pub is_slow: bool,
    /// See `Kept::about_machine`.
    pub about_machine: Option<&'static str>,
}

#[derive(Default)]
struct State {
    wanted: Wanted,
    report: Report,
    /// What the engine has begun without, because the disk was so slow or there was no site. And
    /// since when it waits.
    late: Option<(Instant, Before)>,
    /// Since when the thread waits for the disk. `None`: it waits for something to do.
    busy_since: Option<Instant>,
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

    /// What the network and the exchange have said until now, they have said without this.
    fn comes_late(&self, before: Before) {
        let mut state = self.state();
        state.late = Some((Instant::now(), before));
        (state.wanted.phones, state.wanted.minutes) = (None, None);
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
    pub async fn announce(&self, site: Chosen) {
        self.ask(|wanted, say| wanted.next = Some(Next::New(site, say)))
            .await;
    }

    /// A site that was left out and may work now. It is announced already.
    pub async fn try_again(&self) -> Option<Chosen> {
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
    pub async fn uses(&self, site: Chosen) -> bool {
        let uses = |wanted: &mut Wanted, say| {
            // Too late for that.
            wanted.next = None;
            wanted.uses = Some((site, say));
        };
        self.ask(uses).await.unwrap_or_default()
    }

    /// Where the phones are now. This does not count as long as nobody has asked for `late`, because
    /// it would take the place of what is in there.
    pub fn phones(&self, now: Now, phones: Places) {
        let mut state = self.shared.state();
        if state.late.is_none() {
            state.wanted.phones = Some((now, phones));
            self.shared.changed.notify_all();
        }
    }

    /// How many minutes to the outside are used up now. The same holds as for `phones`: once the
    /// exchange has heard of the earlier ones, it says all of them.
    pub fn minutes(&self, now: Now, parts: Vec<UsedUp>) {
        let mut state = self.shared.state();
        if state.late.is_none() {
            state.wanted.minutes = Some((now, parts));
            self.shared.changed.notify_all();
        }
    }

    /// What the disk has said only after the engine has begun, or before there was a site.
    pub fn late(&self) -> Option<Before> {
        let (since, mut before) = self.shared.state().late.take()?;
        before.places.go_on(since.elapsed());
        minutes::go_on(&mut before.minutes, since.elapsed());
        Some(before)
    }

    /// `late` gives it, to whoever asks once there is a site.
    pub fn comes_late(&self, before: Before) {
        self.shared.comes_late(before);
    }

    /// There is something new in it.
    pub fn journal(&self, book: Arc<Mutex<Book>>) {
        self.want(|wanted| wanted.journal = Some(book));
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
        let state = self.shared.state();
        let is_long = |since: Instant| since.elapsed() >= PATIENCE;
        let is_slow = state.busy_since.is_some_and(is_long);
        Report {
            is_slow,
            ..state.report.clone()
        }
    }
}

/// What the network has to know of the last engine, and through it the exchange.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Before {
    pub places: Places,
    /// The calls for help, the oldest first.
    pub attempts: Vec<(Timestamp, Entry)>,
    /// The minutes to the outside that are used up.
    pub minutes: Vec<UsedUp>,
    /// Whether lines may sign in from this machine. As long as the disk has not said that, none
    /// does.
    pub may_sign_in: bool,
}

/// What the last engine has left.
#[derive(Default)]
pub struct Found {
    pub site: Option<Arc<Site>>,
    pub before: Before,
    /// `None`: whatever happens is only in memory.
    pub journal: Option<Past>,
}

/// The main thread has this while the engine starts. It asks for one thing after the other, and
/// does not wait for ever.
pub struct AtStart {
    opened: oneshot::Receiver<Result<(), InUse>>,
    read: oneshot::Sender<(Clock, bool)>,
    found: oneshot::Receiver<Found>,
    /// For all answers together, because whoever calls meanwhile waits as well.
    patience: Duration,
}

impl AtStart {
    /// Fails if another engine has the folder.
    pub async fn open(&mut self) -> Result<(), InUse> {
        let start = Instant::now();
        let opened = time::timeout(self.patience, &mut self.opened).await;
        self.patience = self.patience.saturating_sub(start.elapsed());
        match opened {
            Ok(Ok(opened)) => opened,
            // Without an answer, the engine goes on by itself.
            _ => Ok(()),
        }
    }

    /// Counts as a start, unless the site comes from elsewhere. `None`: the disk does not answer.
    /// If there is a site on it, `try_again` gives that one later.
    pub async fn read(self, clock: Clock, needs_site: bool) -> Option<Found> {
        // If nobody hears it, nobody answers either.
        let _ = self.read.send((clock, needs_site));
        let mut found = self.found;
        if let Ok(found) = time::timeout(self.patience, &mut found).await {
            return found.ok();
        }
        // What was said before this counts, and later the other side knows that nobody waits.
        found.close();
        found.try_recv().ok()
    }
}

/// The thread for the disk, as long as it does not know what is on it.
pub struct Opening {
    shared: Arc<Shared>,
    opened: oneshot::Sender<Result<(), InUse>>,
    read: oneshot::Receiver<(Clock, bool)>,
    found: oneshot::Sender<Found>,
    machine: Machine,
}

impl Opening {
    /// Which machine this is. Without it, nobody knows that.
    pub fn on(self, machine: Machine) -> Self {
        Self { machine, ..self }
    }

    /// The whole life of the thread. It fails if another engine has the folder. `release` can take
    /// a while, because it reads the program.
    pub fn run<F: Files>(
        self,
        open: impl FnOnce() -> Result<F, InUse>,
        release: impl FnOnce() -> Box<str>,
    ) -> Result<(), InUse> {
        let files = match open() {
            Ok(files) => files,
            Err(InUse) => {
                // If nobody waits for this answer any more, the end of the thread is one as well.
                let _ = self.opened.send(Err(InUse));
                return Err(InUse);
            }
        };
        let _ = self.opened.send(Ok(()));
        self.shared.state().busy_since = None;
        let Ok((clock, needs_site)) = self.read.blocking_recv() else {
            return Ok(());
        };
        self.shared.state().busy_since = Some(Instant::now());
        let mut kept = if needs_site {
            let release = release();
            info!(%release, "looking for what the last engine has left");
            Kept::open(files, world::boot(), &release, clock.now())
        } else {
            Kept::open_uncounted(files, clock.now())
        };
        // Before a site is chosen, so that the next start knows that the engine was still reading.
        let shelf = open_shelf(&kept);
        let (shelf, mut journal) = shelf.unzip();
        let site = needs_site.then(|| kept.choose()).flatten();
        let attempts = journal.as_mut().map(|past| mem::take(&mut past.attempts));
        let before = Before {
            places: kept.read_phones(clock.now().wall),
            attempts: attempts.unwrap_or_default(),
            minutes: kept.read_minutes(clock.now().wall),
            may_sign_in: kept.may_sign_in(&self.machine),
        };
        let mut thread = DiskThread::new(kept, clock, self.shared);
        thread.shelf = shelf;
        // As soon as somebody hears that there is no site, one from the server can come.
        thread.has_read = site.is_none();
        thread.publish();
        let found = Found {
            site,
            before,
            journal,
        };
        if let Err(found) = self.found.send(found) {
            thread.shared.comes_late(found.before);
            thread.kept.came_too_late(clock.now().since_start);
            // The journal has begun without it, and its numbers have nothing to do with those.
            thread.shelf = None;
        }
        thread.has_read = true;
        thread.publish();
        thread.run();
        Ok(())
    }
}

/// `None`: the engine has to do without what is on the disk.
fn open_shelf<F: Files>(kept: &Kept<F>) -> Option<(Shelf<F>, Past)> {
    if kept.reads_nothing() {
        return None;
    }
    let open = || {
        let mut random = SystemRandom::new().ok()?;
        Some(Shelf::open(kept.files().clone(), &mut random))
    };
    // What it says is in the log already.
    catch_unwind(AssertUnwindSafe(open)).ok().flatten()
}

/// `patience` is how long a start waits for the disk.
pub fn begin(patience: Duration) -> (Disk, Opening, AtStart) {
    let shared = Arc::new(Shared::default());
    shared.state().busy_since = Some(Instant::now());
    let (say_opened, opened) = oneshot::channel();
    let (ask, asked) = oneshot::channel();
    let (say_found, found) = oneshot::channel();
    let disk = Disk {
        shared: Arc::clone(&shared),
        _open: Arc::new(Open(Arc::clone(&shared))),
    };
    let opening = Opening {
        shared,
        opened: say_opened,
        read: asked,
        found: say_found,
        machine: Machine::default(),
    };
    let at_start = AtStart {
        opened,
        read: ask,
        found,
        patience,
    };
    (disk, opening, at_start)
}

pub struct DiskThread<F> {
    files: F,
    kept: Kept<F>,
    /// `None`: this run writes down no journal.
    shelf: Option<Shelf<F>>,
    /// What belongs on it.
    book: Option<Arc<Mutex<Book>>>,
    reserve: Reserve,
    has_read: bool,
    clock: Clock,
    shared: Arc<Shared>,
}

/// For tests that begin with what is on the disk.
#[cfg(test)]
pub fn disk<F: Files>(kept: Kept<F>, clock: Clock) -> (Disk, DiskThread<F>) {
    disk_with(kept, None, clock)
}

#[cfg(test)]
pub fn disk_with<F: Files>(
    kept: Kept<F>,
    shelf: Option<Shelf<F>>,
    clock: Clock,
) -> (Disk, DiskThread<F>) {
    let (disk, opening, _) = begin(Duration::ZERO);
    let mut thread = DiskThread::new(kept, clock, opening.shared);
    thread.shelf = shelf;
    thread.has_read = true;
    thread.publish();
    (disk, thread)
}

impl<F: Files> DiskThread<F> {
    fn new(kept: Kept<F>, clock: Clock, shared: Arc<Shared>) -> Self {
        Self {
            files: kept.files().clone(),
            kept,
            shelf: None,
            book: None,
            reserve: Reserve::default(),
            has_read: false,
            clock,
            shared,
        }
    }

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
        if let (Some(shelf), Some(book)) = (&mut self.shelf, &self.book) {
            shelf.end(book, self.clock.now().since_start);
        }
    }

    /// Waits until something is wanted or due. `None`: it is over.
    fn next(&self) -> Option<Wanted> {
        let shelf = self.shelf.as_ref().and_then(Shelf::next_due);
        let others = [self.kept.next_due(), shelf].into_iter().flatten();
        let due = others.fold(self.reserve.next_due(), Duration::min);
        let is_idle = |state: &mut State| state.wanted.is_empty() && !state.is_over;
        let (mut state, changed) = (self.shared.state(), &self.shared.changed);
        state.busy_since = None;
        let waited = changed.wait_timeout_while(state, self.clock.until(due), is_idle);
        let (mut state, waited) = waited.unwrap_or_else(PoisonError::into_inner);
        if state.wanted.is_empty() && !waited.timed_out() {
            return None;
        }
        state.busy_since = Some(Instant::now());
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
        if let Some((now, parts)) = wanted.minutes {
            self.kept.set_minutes(now, parts);
        }
        self.book = wanted.journal.or_else(|| self.book.take());
        if let (Some(shelf), Some(book)) = (&mut self.shelf, &self.book) {
            shelf.catch_up(book, now);
        }
        let now = self.clock.now().since_start;
        self.kept.due(now);
        self.reserve.due(&self.files, now);
        if let Some(shelf) = &mut self.shelf
            && self.reserve.is_missing(&self.files)
        {
            shelf.reserve_is_gone();
        }
    }

    fn publish(&self) {
        let journal = self.shelf.as_ref().and_then(Shelf::next_due);
        let report = Report {
            has_read: self.has_read,
            saved: self.kept.saved().cloned(),
            failed_with: self.kept.failed_with(),
            can_try: self.kept.can_try(),
            breaks: self.kept.breaks().map(Into::into),
            renumbered: self.kept.renumbered(),
            failed_at: self.kept.failed_at().to_vec(),
            reads_nothing: self.kept.reads_nothing(),
            is_full: self.reserve.is_missing(&self.files),
            is_behind: self.kept.is_behind() || journal.is_some(),
            is_slow: false,
            about_machine: self.kept.about_machine(),
        };
        self.shared.state().report = report;
    }
}

#[cfg(test)]
mod tests;
