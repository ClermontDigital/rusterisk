//! The thread that talks to the server, which brings the site and asks how things are.
//!
//! It reads and checks a site by itself, however large that is. The threads that carry calls get it
//! only when nothing is wrong with it.

use std::{
    collections::{BTreeSet, HashSet},
    convert::Infallible,
    fs::{self, Permissions},
    io, mem,
    net::IpAddr,
    os::unix::fs::{FileTypeExt, PermissionsExt},
    path::{Path, PathBuf},
    pin::pin,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use calls::OnLines;
use link::{
    Allow, Broken, EmergencyState, EngineStatus, Event, FORMAT, FrameError, LineStatus,
    OfficeStatus, Order, PROTOCOL, PhoneStatus, Reader, Site, Trunk, Unreadable,
};
use rustix::time::{ClockId, clock_gettime};
use sip::names_an_office;
use thiserror::Error;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    runtime::Runtime,
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::{self, Instant, MissedTickBehavior},
};
use tracing::{error, info, warn};
use types::{
    DeviceId, DeviceKind, DisplayName, ExtensionNumber, JournalId, KeyHash, Lane, LegId, Net,
    OfficeId, RequestId, Timestamp, TrunkId, TrunkState,
    limits::{ALIVE_EVERY, CALLS_PER_TRUNK_WITHOUT_WARNING, SILENT_AFTER, STRANGE_THINGS_TOLD},
};

use crate::{
    apps::{Tickets, is_page},
    complaints::{Complaints, Discreet, first_few, first_names},
    disk::{self, Disk},
    journal::{self, Each, Journal},
    kept::{Chosen, has_phones},
    memory::{self, Level, Memory},
    queue::{Message, Sender},
    voicemail::{self, Voicemail},
    wakes::Wakes,
    watchdog::{self, Pulse},
    world::{self, Clock},
};

const TRY_AGAIN: Duration = Duration::from_secs(1);
/// The silence of the server is counted in looks and not in seconds, as by the watchdog. After a
/// pause of the engine, what the server has said in the meantime is still to be read.
const LISTEN_EVERY: Duration = Duration::from_secs(1);
/// How long the next connection waits for the last one to end.
pub const LAST_ENDS: Duration = Duration::from_millis(200);
const READ_BYTES: usize = 16 * 1024;
/// Whether apps and pages can connect, see `apps.rs`. The pages of the server offer them only to an
/// engine that says so.
const TAKES_APPS: bool = true;
/// Whether there are calls on lines: on every one that `link::check` accepts, with and without a
/// sign-in, by address and by name. The server gives its lines only to an engine that says so.
const USES_LINES: bool = true;
/// So many characters of a warning are told. The server shows no more, and a message has to have
/// room for all of them.
pub const WARNING_CHARACTERS: usize = 200;
/// A warning has room for so many names of lines.
const LINES_NAMED: usize = 2;
/// The exchange and the network each say when they use a new site.
const USERS_OF_A_SITE: usize = 2;

/// Who has a site for the engine. Only the server says for sure which phones there are now: one
/// from the disk can be older.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComesFrom {
    Server,
    Disk,
}

/// What the server wants of the other threads.
#[derive(Debug)]
pub enum Task {
    ServerHere(bool),
    /// Whoever uses it now says so. If one of them drops this without a word, the old one stays.
    Site(Arc<Site>, ComesFrom, mpsc::Sender<()>),
    Look(oneshot::Sender<Seen>),
}

/// What the other threads say about themselves.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Seen {
    pub legs: usize,
    pub emergency_legs: usize,
    pub phones: Vec<PhoneStatus>,
    pub lines: Vec<LineStatus>,
    /// What the exchange knows of them.
    pub on_lines: OnLines,
    /// Who tries from where no phone can be, and how often.
    pub dropped: Vec<(IpAddr, u32)>,
    /// The setting says that nobody can call for help without a sign-in, and that does not hold.
    pub strangers_may_call_anyway: bool,
}

impl Message for Task {
    fn leg(&self) -> Option<LegId> {
        None
    }

    fn is_ending(&self) -> bool {
        false
    }

    fn lane(&self) -> Lane {
        Lane::Ordinary
    }
}

pub struct Link {
    pub path: PathBuf,
    /// The kernel says who connects, and it has to be this one: `limits::SERVER_USER`, except in
    /// tests.
    pub user: u32,
    /// The one in use. `None`: there is none yet.
    pub site: Option<Arc<Site>>,
    /// What is wrong with the settings.
    pub settings: Vec<Box<str>>,
    /// See `Settings::is_shut`.
    pub is_shut: bool,
    /// See `Settings::is_hidden`.
    pub is_hidden: bool,
    /// Where the phones are, as the settings say.
    pub local: Vec<Net>,
    /// Those of the exchange.
    pub calls: calls::Settings,
    /// `LAST_ENDS`, except in tests.
    pub last_ends: Duration,
}

pub struct LinkThread {
    pub link: Link,
    pub clock: Clock,
    pub to_exchange: Sender<Task>,
    pub memory: Memory,
    pub disk: Disk,
    pub journal: Journal,
    pub wakes: Wakes,
    pub voicemail: Voicemail,
    /// For the pages that come in elsewhere.
    pub tickets: Tickets,
}

impl LinkThread {
    /// Goes on until the other end of `end` is gone.
    pub fn run(self, runtime: &Runtime, end: oneshot::Receiver<()>, pulse: &Pulse) {
        let Link {
            path,
            user,
            site,
            settings,
            is_shut,
            is_hidden,
            local,
            calls,
            last_ends,
        } = self.link;
        let door = Door {
            path,
            user,
            last_ends,
            clock: self.clock,
            desk: Arc::new(Desk {
                journal: self.journal,
                wakes: self.wakes,
                clock: self.clock,
                turned_away: Mutex::default(),
                not_used: Mutex::default(),
                site: Mutex::new(site),
                settings,
                is_shut,
                is_hidden,
                local,
                calls,
                to_exchange: self.to_exchange,
                memory: self.memory,
                disk: self.disk,
                voicemail: self.voicemail,
                tickets: self.tickets,
                changing: tokio::sync::Mutex::default(),
            }),
        };
        runtime.block_on(async {
            tokio::select! {
                _ = end => {}
                never = door.serve() => match never {},
                never = door.desk.try_again() => match never {},
                never = beat(pulse, &door.desk.memory) => match never {},
            }
        });
    }
}

/// Also says when there is not much memory left, and when there is enough again.
async fn beat(pulse: &Pulse, memory: &Memory) -> Infallible {
    let mut told = Level::default();
    loop {
        pulse.beat();
        if let Some(level) = memory.news(&mut told) {
            let used_mb = used_kb() / 1024;
            match level.warning() {
                Some(warning) => warn!(used_mb, "{warning}"),
                None => info!(used_mb, "the engine uses less memory again"),
            }
        }
        time::sleep(watchdog::wait(None)).await;
    }
}

/// Lets the server in, and nobody else.
struct Door {
    path: PathBuf,
    user: u32,
    last_ends: Duration,
    clock: Clock,
    desk: Arc<Desk>,
}

impl Door {
    /// Calls do not need the server, so nothing that goes wrong here ends the engine.
    async fn serve(&self) -> Infallible {
        let mut has_trouble = false;
        let mut current = None;
        loop {
            let error = match open(&self.path) {
                Ok(listener) => {
                    if mem::take(&mut has_trouble) {
                        info!("the server can connect again");
                    }
                    self.accept(&listener, &mut current).await
                }
                Err(error) => error,
            };
            if !mem::replace(&mut has_trouble, true) {
                let path = self.path.display();
                error!(%path, %error, "the server cannot connect. Calls go on without it");
            }
            time::sleep(TRY_AGAIN).await;
        }
    }

    async fn accept(
        &self,
        listener: &UnixListener,
        current: &mut Option<JoinHandle<()>>,
    ) -> io::Error {
        let mut refused = Complaints::default();
        loop {
            let stream = match listener.accept().await {
                Ok((stream, _)) => stream,
                Err(error) => return error,
            };
            let why = match stream.peer_cred() {
                Ok(peer) if peer.uid() != self.user => "this user is not the server",
                Ok(_) => {
                    if !goes_on(current, self.last_ends).await {
                        *current = Some(tokio::spawn(Arc::clone(&self.desk).talk(stream)));
                        continue;
                    }
                    "the server has a connection already"
                }
                Err(_) => "the system does not say who it is",
            };
            if let Some(unsaid) = refused.add(self.clock.now().since_start) {
                warn!(unsaid, why, "closed a connection for the server");
            }
        }
    }
}

/// The server may have gone, and the engine is still busy with what it wanted last.
async fn goes_on(connection: &mut Option<JoinHandle<()>>, at_most: Duration) -> bool {
    let Some(last) = connection else {
        return false;
    };
    let goes_on = time::timeout(at_most, last).await.is_err();
    if !goes_on {
        *connection = None;
    }
    goes_on
}

/// From here on, whoever comes to this socket comes to this engine and to no other. So the folder has
/// to be its own before that.
pub fn open(path: &Path) -> io::Result<UnixListener> {
    // An engine that was killed leaves its socket behind. Nothing else is ever removed.
    if fs::symlink_metadata(path).is_ok_and(|found| found.file_type().is_socket()) {
        fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    // Whoever may come is another user, and here nobody can say which. So everyone may knock.
    fs::set_permissions(path, Permissions::from_mode(0o666))?;
    Ok(listener)
}

/// Why a connection has ended.
#[derive(Debug, Error)]
enum Over {
    #[error("it has closed the connection")]
    Closed,
    #[error("it was silent for {} seconds", SILENT_AFTER.as_secs())]
    Silent,
    #[error("it has to hear again which site is in use")]
    News,
    #[error("it did not say which version of the messages it speaks")]
    NoHello,
    #[error("it speaks version {0} of the messages, and not {ours}", ours = PROTOCOL)]
    OtherVersion(u16),
    #[error(transparent)]
    Broken(#[from] io::Error),
    #[error(transparent)]
    Senseless(#[from] FrameError),
}

/// Answers the server.
struct Desk {
    journal: Journal,
    /// Whose apps a push has to wake. Only a server that is here hears of it.
    wakes: Wakes,
    clock: Clock,
    /// Servers that cannot work with this engine. They may try again for hours.
    turned_away: Mutex<Complaints>,
    /// What the server has said and the engine does not use. It may say so again and again as well.
    not_used: Mutex<Complaints>,
    site: Mutex<Option<Arc<Site>>>,
    /// What is wrong with them.
    settings: Vec<Box<str>>,
    is_shut: bool,
    is_hidden: bool,
    local: Vec<Net>,
    calls: calls::Settings,
    to_exchange: Sender<Task>,
    memory: Memory,
    disk: Disk,
    voicemail: Voicemail,
    tickets: Tickets,
    /// Held while the other threads get a site, so that there is one at a time.
    changing: tokio::sync::Mutex<()>,
}

/// What `Hello` says, as far as it can change without the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Known {
    revision: u64,
    set_aside: Option<u64>,
    journal: JournalId,
}

/// While it exists, the exchange knows that the server is here. A panic drops it as well.
struct Here<'a>(&'a Desk);

impl<'a> Here<'a> {
    fn new(desk: &'a Desk) -> Self {
        info!("the server has connected");
        // Whatever the exchange had for a server before this one.
        desk.wakes.forget();
        desk.ask(Task::ServerHere(true));
        Self(desk)
    }
}

impl Drop for Here<'_> {
    fn drop(&mut self) {
        self.0.journal.hang_up();
        self.0.wakes.forget();
        self.0.ask(Task::ServerHere(false));
    }
}

impl Desk {
    fn site(&self) -> Option<Arc<Site>> {
        self.site
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// There are never more than two questions at a time, so there is always room.
    fn ask(&self, task: Task) {
        let _ = self.to_exchange.send(task);
    }

    async fn talk(self: Arc<Self>, stream: UnixStream) {
        let Err(why) = self.converse(stream).await;
        if !matches!(why, Over::NoHello | Over::OtherVersion(_)) {
            info!(%why, "the server is gone");
            return;
        }
        if let Some(unsaid) = self.count(&self.turned_away) {
            warn!(unsaid, %why, "closed the connection of a server");
        }
    }

    /// One more of these. If it is time to say it, gives how many were not said.
    fn count(&self, complaints: &Mutex<Complaints>) -> Option<u64> {
        let mut complaints = complaints.lock().unwrap_or_else(PoisonError::into_inner);
        complaints.add(self.clock.now().since_start)
    }

    fn refuse(&self, revision: u64, broken: Vec<Broken>) -> Event {
        // The server gets the whole names, because it leaves out the rows that are wrong.
        let first = broken
            .first()
            .map(|Broken { row, rule }| Discreet(format_args!("{row}: {rule}")).to_string());
        let rules = broken.len();
        if let Some(unsaid) = self.count(&self.not_used) {
            warn!(
                unsaid,
                revision, rules, first, "refused a site. The one before stays in use"
            );
        }
        Event::rejected(revision, broken)
    }

    async fn converse(self: &Arc<Self>, mut stream: UnixStream) -> Result<Infallible, Over> {
        let mut known = self.known();
        say(&mut stream, &self.hello(known)).await?;
        let mut here = None;
        let mut reader = Reader::<Order>::new();
        let mut bytes = vec![0; READ_BYTES];
        let mut alive = time::interval_at(Instant::now() + ALIVE_EVERY, ALIVE_EVERY);
        alive.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut look = time::interval_at(Instant::now() + LISTEN_EVERY, LISTEN_EVERY);
        look.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut silence = Duration::ZERO;
        loop {
            while let Some(message) = next_to_say(here.is_some(), &self.wakes, &self.journal)? {
                send(&mut stream, &message).await?;
            }
            tokio::select! {
                // What has come counts before the silence.
                biased;
                _ = alive.tick() => {
                    // The server decides by what `Hello` says, and each connection has only one.
                    if self.known() != known {
                        return Err(Over::News);
                    }
                    say(&mut stream, &Event::Alive).await?;
                    let lost = self.wakes.lost();
                    if lost > 0 {
                        warn!(lost, "the server did not hear of calls that wake apps: too many at once");
                    }
                }
                length = stream.read(&mut bytes) => {
                    let length = length?;
                    if length == 0 {
                        return Err(Over::Closed);
                    }
                    reader.add(bytes.get(..length).unwrap_or_default());
                    while let Some(order) = reader.next()? {
                        let has_greeted = here.is_some();
                        let mut answer = pin!(self.answer(order, known.journal, &mut here));
                        // The disk can take its time. The server must not think that we are gone,
                        // and a call that wakes an app does not wait for an answer to something
                        // else: the phone has only seconds to ring.
                        let answer = loop {
                            while has_greeted && let Some(wake) = self.wakes.next() {
                                say(&mut stream, &wake).await?;
                            }
                            tokio::select! {
                                answer = &mut answer => break answer?,
                                _ = alive.tick() => say(&mut stream, &Event::Alive).await?,
                                () = self.wakes.news(), if has_greeted => {}
                            }
                        };
                        if let Some(answer) = answer {
                            say(&mut stream, &answer).await?;
                            if let Event::Applied { revision, .. } = answer {
                                known.revision = revision;
                            }
                        }
                    }
                    look.reset();
                    silence = Duration::ZERO;
                }
                () = self.journal.news() => {}
                () = self.wakes.news() => {}
                _ = look.tick() => {
                    silence = silence.saturating_add(LISTEN_EVERY);
                    if silence >= SILENT_AFTER {
                        return Err(Over::Silent);
                    }
                }
            }
        }
    }

    fn known(&self) -> Known {
        Known {
            revision: self.site().map_or(0, |site| site.revision),
            set_aside: self.disk.report().failed_with,
            journal: self.journal.id(),
        }
    }

    fn hello(&self, known: Known) -> Event {
        let Known {
            revision,
            set_aside,
            journal,
        } = known;
        Event::Hello {
            protocol: PROTOCOL,
            formats: vec![FORMAT],
            database: self.site().map(|site| site.database),
            revision,
            set_aside,
            journal,
            uses_lines: USES_LINES,
        }
    }

    /// The same words can mean something else in another version, so nothing counts before `Hello`.
    /// `told` is the name of the journal that the server has heard.
    async fn answer<'a>(
        self: &'a Arc<Self>,
        order: Result<Order, Unreadable>,
        told: JournalId,
        here: &mut Option<Here<'a>>,
    ) -> Result<Option<Event>, Over> {
        let answer = match order {
            Ok(Order::Alive) => None,
            Ok(Order::Hello {
                protocol,
                journal,
                calls_seen: calls,
                emergency_seen: emergency,
                lines_seen: lines,
            }) => {
                if protocol != PROTOCOL {
                    return Err(Over::OtherVersion(protocol));
                }
                // Only the first one says what the server has.
                if here.is_none() {
                    *here = Some(Here::new(self));
                    let seen = Each {
                        calls,
                        emergency,
                        lines,
                    };
                    self.journal.hello(told, journal, &seen);
                }
                None
            }
            _ if here.is_none() => return Err(Over::NoHello),
            Ok(Order::Seen { store, seq }) => {
                self.journal.seen(store, seq);
                None
            }
            Ok(Order::Apply { site, allow }) => {
                let desk = Arc::clone(self);
                // It goes on to its end, also if the server is gone by then.
                let applied = tokio::spawn(async move { desk.apply(*site, allow).await });
                Some(applied.await.map_err(io::Error::from)?)
            }
            Ok(Order::Status) => self.status().await,
            Ok(Order::MarkHeard {
                request,
                extension,
                message,
            }) => {
                let change = voicemail::Change::Heard(extension, message);
                Some(self.change_voicemail(request, change).await)
            }
            Ok(Order::DeleteMessage {
                request,
                extension,
                message,
            }) => {
                let change = voicemail::Change::Delete(extension, message);
                Some(self.change_voicemail(request, change).await)
            }
            Ok(Order::EraseMessages { request, extension }) => {
                // The server may go by another database, or by an older copy of this one.
                let is_here = |site: Arc<Site>| site.extensions.iter().any(|it| it.id == extension);
                if self.site().is_some_and(is_here) {
                    let failed = Some(STILL_HERE.into());
                    Some(Event::Done { request, failed })
                } else {
                    let change = voicemail::Change::Erase(extension);
                    Some(self.change_voicemail(request, change).await)
                }
            }
            Ok(Order::Ticket {
                request,
                device,
                hash,
            }) => {
                let failed = self.keep_ticket(device, hash).err().map(Into::into);
                Some(Event::Done { request, failed })
            }
            Err(Unreadable::Site { revision, why }) => Some(self.refuse(revision, vec![rule(why)])),
            // A newer server can want things that this engine does not know.
            Err(Unreadable::Other { why }) => {
                if let Some(unsaid) = self.count(&self.not_used) {
                    warn!(unsaid, %why, "the server said something that cannot be read");
                }
                None
            }
            Err(Unreadable::Entry { .. }) => None,
        };
        Ok(answer)
    }

    /// From now on, whoever comes with this ticket is this page.
    fn keep_ticket(&self, device: DeviceId, hash: KeyHash) -> Result<(), &'static str> {
        if !self.site().is_some_and(|site| is_page(&site, &device)) {
            return Err(NO_SUCH_PAGE);
        }
        let now = self.clock.now().since_start;
        self.tickets.add(now, device, hash)
    }

    async fn change_voicemail(&self, request: RequestId, change: voicemail::Change) -> Event {
        let failed = self.voicemail.change(change).await.err();
        Event::Done { request, failed }
    }

    async fn apply(&self, mut site: Site, allow: Allow) -> Event {
        let revision = site.revision;
        let _alone = self.changing.lock().await;
        // Before anything else, so that nobody uses a line without the password that it has.
        if let Some(own) = self.site() {
            site.keep_passwords(&own);
        }
        let is_without = site.trunks.iter().any(Trunk::lacks_password);
        let disk = self.disk.report();
        // A disk that was too slow for the start can have it as well.
        let comes_late = disk.can_try && self.site().is_none();
        if is_without && (!disk.has_read || comes_late) {
            return self.refuse(revision, vec![rule(NO_PASSWORD_YET)]);
        }
        let accidents = || {
            if self.is_too_early(&site, allow) {
                return vec![rule(TOO_EARLY)];
            }
            accidents(self.site().as_deref(), &site, allow)
        };
        let broken = link::check(&site).map_or_else(|broken| broken, |()| accidents());
        if !broken.is_empty() {
            return self.refuse(revision, broken);
        }
        let Some(site) = Chosen::new(Arc::new(site)) else {
            return self.refuse(revision, vec![rule(IS_A_REST)]);
        };
        self.disk.announce(site.clone()).await;
        if !self.hand_over(site.site(), ComesFrom::Server).await {
            self.disk.take_back();
            let why = "The engine has too much to do to take it now. Send it again.";
            return self.refuse(revision, vec![rule(why)]);
        }
        info!(revision, "using a new site");
        let saved = self.disk.uses(site).await;
        Event::Applied { revision, saved }
    }

    /// If the engine is without a site only because its disk is slow, or because it reads nothing,
    /// nobody can say what would be an accident. One without phones can wait, because it helps
    /// nobody.
    fn is_too_early(&self, site: &Site, allow: Allow) -> bool {
        let disk = self.disk.report();
        let is_unknown = !disk.has_read || disk.can_try || disk.reads_nothing;
        self.site().is_none() && is_unknown && !has_phones(site) && !allow.other_database
    }

    /// Whether all threads use it now.
    async fn hand_over(&self, site: &Arc<Site>, from: ComesFrom) -> bool {
        let (use_it, mut in_use) = mpsc::channel(USERS_OF_A_SITE);
        self.ask(Task::Site(Arc::clone(site), from, use_it));
        // Without a deadline, here and in `look`. A thread that hangs ends the engine, and a "no"
        // would be wrong if the others used the site a moment later.
        for _ in 0..USERS_OF_A_SITE {
            if in_use.recv().await.is_none() {
                return false;
            }
        }
        let old = self.site();
        let before = no_way_in(self.is_shut, old.as_deref());
        *self.site.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(site));
        let now = no_way_in(self.is_shut, Some(site.as_ref()));
        if let Some(warning) = now.filter(|_| before.is_none()) {
            warn!("{warning}");
        }
        let before = about_minutes(&self.calls, old.as_deref());
        for warning in about_minutes(&self.calls, Some(site.as_ref())) {
            if !before.contains(&warning) {
                warn!("{warning}");
            }
        }
        true
    }

    /// While the engine has no phones because it has failed with their site, that site may be worth
    /// another try. It does not take a server, only a time without calls.
    async fn try_again(&self) -> Infallible {
        loop {
            time::sleep(TRY_AGAIN).await;
            if !self.disk.report().can_try {
                continue;
            }
            let _alone = self.changing.lock().await;
            let is_quiet = |seen: Seen| seen.legs == 0 && seen.emergency_legs == 0;
            if !self.look().await.is_some_and(is_quiet) {
                continue;
            }
            let Some(site) = self.disk.try_again().await else {
                continue;
            };
            if self.hand_over(site.site(), ComesFrom::Disk).await {
                self.disk.uses(site).await;
            } else {
                self.disk.take_back();
            }
        }
    }

    /// `None` if the other threads have no time to answer.
    async fn look(&self) -> Option<Seen> {
        let (say, seen) = oneshot::channel();
        self.ask(Task::Look(say));
        seen.await.ok()
    }

    /// `None`: the server has to ask again.
    async fn status(&self) -> Option<Event> {
        let seen = self.look().await?;
        let site = self.site();
        let offices = site.as_deref().map(|site| offices(site, &seen.lines));
        let lines = site.as_deref();
        let lines = lines.map(|site| of_site(site, seen.lines, &seen.on_lines));
        let disk = self.disk.report();
        let is_on_disk = |site| disk.saved.as_ref().is_some_and(|it| Arc::ptr_eq(it, site));
        let saved = site.as_ref().is_some_and(is_on_disk);
        let now = self.clock.now().wall;
        let facts = Facts {
            site: site.as_deref(),
            phones: &seen.phones,
            level: self.memory.level(),
            disk: &disk,
            journal: self.journal.report(now),
            settings: &self.settings,
            is_shut: self.is_shut,
            is_hidden: self.is_hidden,
            local: &self.local,
            calls: &self.calls,
            strangers_may_call_anyway: seen.strangers_may_call_anyway,
            now,
        };
        let warnings = facts.warnings();
        Some(Event::Status(Box::new(EngineStatus {
            version: env!("CARGO_PKG_VERSION").into(),
            revision: site.map_or(0, |site| site.revision),
            saved,
            takes_apps: TAKES_APPS,
            takes_messages: self.voicemail.takes_messages(),
            legs: seen.legs.try_into().unwrap_or(u16::MAX),
            emergency_legs: seen.emergency_legs.try_into().unwrap_or(u16::MAX),
            memory_kb: used_kb(),
            processor_ms: processor_ms(),
            phones: seen.phones,
            lines: lines.unwrap_or_default(),
            offices: offices.unwrap_or_default(),
            minutes: seen.on_lines.minutes,
            overseas_minutes: seen.on_lines.overseas_minutes,
            dropped: seen.dropped,
            warnings,
        })))
    }
}

/// What there can be to warn of.
struct Facts<'a> {
    site: Option<&'a Site>,
    phones: &'a [PhoneStatus],
    level: Level,
    disk: &'a disk::Report,
    journal: journal::Report,
    settings: &'a [Box<str>],
    is_shut: bool,
    is_hidden: bool,
    local: &'a [Net],
    calls: &'a calls::Settings,
    strangers_may_call_anyway: bool,
    now: Timestamp,
}

impl Facts<'_> {
    /// Everything that somebody should look at.
    fn warnings(&self) -> Vec<Box<str>> {
        let Self { disk, journal, .. } = self;
        let nobody_can_sign_in = self.site.is_none_or(Site::nobody_can_sign_in);
        let mut lines = self.site.into_iter().flat_map(|site| &site.trunks);
        let signs_in = lines.any(|line| line.sign_in.as_ref().is_some_and(|it| it.register));
        let texts = [
            self.site.is_none().then(|| no_site(disk)),
            nobody_can_sign_in.then_some(NOBODY_CAN_SIGN_IN),
            self.strangers_may_call_anyway.then_some(STRANGERS_MAY_CALL),
            no_way_in(self.is_shut, self.site),
            self.level.warning(),
            disk.is_full.then_some(DISK_IS_FULL),
            disk.is_behind.then_some(DISK_IS_BEHIND),
            disk.is_slow.then_some(DISK_IS_SLOW),
            disk.reads_nothing.then_some(READS_NOTHING),
            journal.is_server_wrong.then_some(SERVER_IS_WRONG),
            journal.is_in_memory.then_some(ONLY_IN_MEMORY),
            journal.leaves_some.then_some(LEAVES_SOME),
            disk.about_machine.filter(|_| signs_in),
        ];
        let is_recent = |at: &&Timestamp| world::is_within_a_day(**at, self.now);
        let failures = disk.failed_at.iter().filter(is_recent).count();
        let breaks = disk.breaks.as_ref();
        let renumbered = disk.renumbered.iter().map(|it| &it.before);
        let renumbered = first_names(renumbered);
        let without_office = self.site.map(|site| without_office(site, self.phones));
        let without_office = first_names(without_office.unwrap_or_default());
        let small_lines = self.site.map(small_lines).unwrap_or_default();
        let small_lines = first_few(LINES_NAMED, small_lines);
        let wide_lines = self.site.map(|site| wide_lines(site, self.local));
        let wide_lines = first_few(LINES_NAMED, wide_lines.unwrap_or_default());
        let hidden = self.site.filter(|_| self.is_hidden);
        let hidden = first_few(LINES_NAMED, hidden.map(lines_outside).unwrap_or_default());
        let lost = lost(&journal.lost);
        let more = [
            (failures > 0).then(|| format!("{HAS_FAILED} {failures}")),
            disk.failed_with.map(|it| format!("{SET_ASIDE} {it}")),
            breaks.map(|it| format!("{BREAKS_A_RULE} {it}")),
            (!lost.is_empty()).then(|| format!("{JOURNAL_WAS_FULL} {lost}")),
            (!renumbered.is_empty()).then(|| format!("{RENUMBERED} {renumbered}")),
            (!without_office.is_empty()).then(|| format!("{WITHOUT_OFFICE} {without_office}")),
            (!small_lines.is_empty()).then(|| format!("{SMALL_LINES} {small_lines}")),
            (!wide_lines.is_empty()).then(|| format!("{WIDE_LINES} {wide_lines}")),
            (!hidden.is_empty()).then(|| format!("{HIDDEN_FROM_LINES} {hidden}")),
        ];
        let minutes = about_minutes(self.calls, self.site);
        let texts = texts.into_iter().flatten().chain(minutes).map(shortened);
        let more = more.iter().flatten().map(|it| shortened(it));
        let settings = self.settings.iter().map(|it| shortened(it));
        texts.chain(settings).chain(more).collect()
    }
}

fn shortened(text: &str) -> Box<str> {
    text.chars().take(WARNING_CHARACTERS).collect()
}

/// Extensions with a desk phone that may be in another office than we think. Their numbers say more
/// to a person than the IDs of the phones, and there is room for ten of them.
fn without_office<'a>(site: &'a Site, phones: &[PhoneStatus]) -> Vec<&'a ExtensionNumber> {
    let phones: HashSet<&DeviceId> = site.without_office(phones).into_iter().collect();
    let extensions = site.extensions.iter();
    let their = extensions.filter(|it| it.devices.iter().any(|phone| phones.contains(&phone.id)));
    their.map(|it| &it.number).collect()
}

/// The lines for calls to emergency services that have no room for a third one.
fn small_lines(site: &Site) -> Vec<&DisplayName> {
    let has_route = |line: &&Trunk| site.emergency.iter().any(|it| it.trunk == line.id);
    let lines = site.trunks.iter().filter(has_route);
    let small = lines.filter(|line| line.calls < CALLS_PER_TRUNK_WITHOUT_WARNING);
    small.map(|line| &line.name).collect()
}

/// The lines that name so many addresses where phones are that none of them counts as theirs.
fn wide_lines<'a>(site: &'a Site, local: &[Net]) -> Vec<&'a DisplayName> {
    let lines = site.trunks.iter();
    let wide = lines.filter(|line| names_an_office(&line.networks, local));
    wide.map(|line| &line.name).collect()
}

/// How many entries are lost of which store, the worst first.
fn lost(entries: &Each<u64>) -> String {
    let stores = [
        (entries.emergency, "000"),
        (entries.lines, "lines"),
        (entries.calls, "calls"),
    ];
    let some = stores.into_iter().filter(|(count, _)| *count > 0);
    let named: Vec<_> = some
        .map(|(count, about)| format!("{count} about {about}"))
        .collect();
    named.join(", ")
}

/// Signalling and this thread can have another site for a moment, so it counts what this one has.
fn of_site(site: &Site, lines: Vec<LineStatus>, on_lines: &OnLines) -> Vec<LineStatus> {
    let of_site = |mut status: LineStatus| {
        let line = site.trunks.iter().find(|line| line.id == status.trunk)?;
        status.lacks_password = line.lacks_password();
        let mut others = on_lines.lines.iter();
        if let Some(on_line) = others.find(|it| it.trunk == status.trunk) {
            status.calls = on_line.calls.try_into().unwrap_or(u16::MAX);
            status.minutes = on_line.minutes;
            status.unknown.clone_from(&on_line.unknown);
            // Where its messages come from matters more than where it wants its sound, because
            // without that no call comes in. So those stand at the end.
            let for_calls = std::mem::take(&mut status.unlisted);
            let for_sound = on_line.unlisted.iter().copied();
            let for_sound = for_sound.filter(|address| !for_calls.contains(address));
            let all: Vec<_> = for_sound.chain(for_calls.iter().copied()).collect();
            let too_many = all.len().saturating_sub(STRANGE_THINGS_TOLD);
            status.unlisted = all.into_iter().skip(too_many).collect();
        }
        Some(status)
    };
    lines.into_iter().filter_map(of_site).collect()
}

/// What a call to emergency services would find. Only a line with a route counts, although the
/// others are tried as well.
fn offices(site: &Site, lines: &[LineStatus]) -> Vec<OfficeStatus> {
    let is_ready = |line: TrunkId| {
        let mut lines = lines.iter();
        lines.any(|it| it.trunk == line && it.state == TrunkState::Ready)
    };
    let with_route = site.trunks.iter();
    let with_route = with_route.filter(|line| site.emergency.iter().any(|it| it.trunk == line.id));
    let ready: Vec<OfficeId> = with_route
        .filter(|line| is_ready(line.id))
        .map(|line| line.office)
        .collect();
    let of = |office: OfficeId| match ready.contains(&office) {
        _ if site.emergency.is_empty() => EmergencyState::NoRoute,
        true => EmergencyState::LineAnswers,
        false if !ready.is_empty() => EmergencyState::OtherOffice,
        false => EmergencyState::NoTrunkAnswers,
    };
    let offices = site.offices.iter().map(|office| office.id);
    offices
        .map(|office| OfficeStatus {
            office,
            emergency: of(office),
        })
        .collect()
}

/// 0 if the system does not say it.
fn used_kb() -> u32 {
    let used = memory::used().unwrap_or_default() / 1024;
    used.try_into().unwrap_or(u32::MAX)
}

fn processor_ms() -> u64 {
    let used = Duration::try_from(clock_gettime(ClockId::ProcessCPUTime)).unwrap_or_default();
    used.as_millis().try_into().unwrap_or(u64::MAX)
}

/// For the log and for the server.
pub fn no_site(disk: &disk::Report) -> &'static str {
    match disk.failed_with {
        Some(_) => NO_OTHER_SITE,
        None => NO_SITE,
    }
}

/// The lines whose providers know us by our address on the internet.
fn lines_outside(site: &Site) -> Vec<&DisplayName> {
    let outside = site.trunks.iter().filter(|line| !line.inside);
    outside.map(|line| &line.name).collect()
}

/// For the log and for the server. `is_shut` is what it is in `Link`.
pub fn no_way_in(is_shut: bool, site: Option<&Site>) -> Option<&'static str> {
    let extensions = site.into_iter().flat_map(|site| &site.extensions);
    let mut devices = extensions.flat_map(|it| &it.devices);
    let has_desk_phone = devices.any(|it| it.kind == DeviceKind::Desk);
    (is_shut && has_desk_phone).then_some(NO_WAY_IN)
}

/// For the log and for the server: which limits of the site do not hold, because the engine has
/// smaller ones of its own.
pub fn about_minutes(settings: &calls::Settings, site: Option<&Site>) -> Vec<&'static str> {
    let site = site.filter(|site| !site.trunks.is_empty());
    let Some(spending) = site.and_then(|site| site.spending.as_ref()) else {
        return Vec::new();
    };
    let is_less = spending.minutes_a_day > settings.most_minutes;
    let is_less_overseas = spending.overseas_minutes_a_day > settings.most_overseas_minutes;
    let texts = [
        (settings.most_minutes == 0).then_some(NO_MINUTES),
        (is_less && settings.most_minutes > 0).then_some(FEWER_MINUTES),
        (is_less_overseas && !spending.overseas.is_empty()).then_some(FEWER_OVERSEAS_MINUTES),
    ];
    texts.into_iter().flatten().collect()
}

const NO_MINUTES: &str = "RUSTERISK_MOST_MINUTES_A_DAY is missing or 0, so no call goes outside \
     but those to emergency services.";

const FEWER_MINUTES: &str = "The minutes to the outside end earlier than the pages say, because \
     RUSTERISK_MOST_MINUTES_A_DAY is a smaller number.";

const FEWER_OVERSEAS_MINUTES: &str = "The minutes overseas end earlier than the pages say, because \
     RUSTERISK_MOST_OVERSEAS_MINUTES_A_DAY is missing or a smaller number.";

/// Not true any more once desk phones can connect over 5061 from anywhere.
const NO_WAY_IN: &str = "No desk phone can connect, and none can call 000: RUSTERISK_LOCAL_NETS \
     names no IPv4 network. Name there those of the phones. With RUSTERISK_PLACE=cloud, they have \
     to be behind a VPN.";

const NO_SITE: &str =
    "The engine has no site yet, so there are no phones. It waits for the server.";

/// The server does not send that one again by itself.
const NO_OTHER_SITE: &str = "The engine has failed with its site and has no other one, so there \
     are no phones. To have them back, change something or use \"Try again\".";

const TOO_EARLY: &str = "The engine does not know yet which site is on its disk, so it takes none \
     without phones. Send it again.";

const NO_PASSWORD_YET: &str = "The engine has not read its disk yet, and the password of a line may be \
     there. Send it again.";

pub const IS_A_REST: &str = "The revision of a site has to be 1 or more. With 0, it is only what was \
     left of another one.";

const DISK_IS_FULL: &str = "The disk is full, and the engine has no reserve left on it.";

pub const DISK_IS_SLOW: &str =
    "The disk does not answer. Until it does, the engine keeps nothing of what happens.";

const DISK_IS_BEHIND: &str = "The engine cannot write to its disk, and tries again every 10 \
     seconds. Until then, a new start would begin with what is older.";

const READS_NOTHING: &str = "The engine has failed again and again while it was reading its disk, \
     so it reads as little as it can.";

const NOBODY_CAN_SIGN_IN: &str = "No phone can sign in until the server sends its site. Until \
     then, do not count on any of them for a call to emergency services.";

const STRANGERS_MAY_CALL: &str = "RUSTERISK_EMERGENCY_WITHOUT_SIGN_IN is `no`, but that does not \
     hold until the server sends its site. Until then, a phone on a local network can call \
     emergency services without a sign-in.";

/// The way back to an older site has given them to somebody else.
const RENUMBERED: &str = "Until the server sends its site, somebody else than before has these \
     numbers:";

const WITHOUT_OFFICE: &str = "Nobody knows in which office these have a desk phone, so a call for \
     help may show the wrong address:";

/// Of 3, `CALLS_PER_TRUNK_WITHOUT_WARNING`.
const SMALL_LINES: &str = "Two calls to 000 can fill these lines, as they carry fewer than 3 at \
     once. Ask their providers for more:";

/// Of 4, `LOCAL_ADDRESSES_PER_TRUNK`.
const WIDE_LINES: &str = "These lines name more than 4 local addresses, so for 000 all count as \
     phones. Name only the provider's:";

const HIDDEN_FROM_LINES: &str = "Lines on the internet may send us no sound until \
     RUSTERISK_EXTERNAL_ADDRESS is our public address:";

const HAS_FAILED: &str =
    "The engine has ended without being asked to. So often in the last 24 hours:";

const SET_ASIDE: &str =
    "The engine has failed with a site of the server, and goes on without it. Its revision:";

/// Another release has kept it, and had other rules.
const BREAKS_A_RULE: &str = "The site that the engine has kept breaks a rule:";

const JOURNAL_WAS_FULL: &str = "The server was away for so long that the journal had no room. At \
     most so many entries are lost:";

const SERVER_IS_WRONG: &str = "The server says that it has entries of the journal that the engine \
     has never made. So it gets none of them.";

const ONLY_IN_MEMORY: &str = "The engine could not read its journal when it started, so the journal \
     of this run is only in memory. Start the engine again when nobody calls.";

const LEAVES_SOME: &str = "On the disk of the engine, there may be entries of the journal that the \
     server does not have and will not get. They are in the folders journal, emergency and lines.";

const NO_SUCH_PAGE: &str = "The engine has no site with this browser in it.";

const STILL_HERE: &str = "The engine has a site with this extension in it.";

/// What goes to the server next, with its length in front. A push must not wait behind all that
/// the journal has for a server that was away. And for the exchange a server is only there once
/// it has greeted, so before that it hears of no push.
fn next_to_say(
    has_greeted: bool,
    wakes: &Wakes,
    journal: &Journal,
) -> Result<Option<Vec<u8>>, Over> {
    let wake = if has_greeted { wakes.next() } else { None };
    match wake {
        Some(event) => Ok(Some(link::write(&event)?)),
        None => Ok(journal.next()),
    }
}

async fn say(stream: &mut UnixStream, event: &Event) -> Result<(), Over> {
    send(stream, &link::write(event)?).await
}

async fn send(stream: &mut UnixStream, message: &[u8]) -> Result<(), Over> {
    let sent = time::timeout(SILENT_AFTER, stream.write_all(message)).await;
    sent.map_err(|_| Over::Silent)??;
    Ok(())
}

fn rule(rule: impl Into<Box<str>>) -> Broken {
    Broken {
        row: "site".into(),
        rule: rule.into(),
    }
}

/// What follows every rule and is still a mistake most of the time, unless the server says that it
/// is meant.
fn accidents(old: Option<&Site>, new: &Site, allow: Allow) -> Vec<Broken> {
    let Some(old) = old else {
        return Vec::new();
    };
    let accidents = [
        (
            has_phones(old) && !has_phones(new) && !allow.remove_all_phones,
            "This would remove every phone.",
        ),
        (
            old.database != new.database && !allow.other_database,
            "This is the site of another database.",
        ),
    ];
    let accidents = accidents.into_iter().filter(|(is_one, _)| *is_one);
    let mut accidents: Vec<Broken> = accidents.map(|(_, text)| rule(text)).collect();
    if !allow.remove_emergency {
        let (before, after) = (offices_with_routes(old), offices_with_routes(new));
        accidents.extend(before.difference(&after).map(|office| {
            rule(format!(
                "This would remove the last route to emergency services of office {office}."
            ))
        }));
    }
    accidents
}

/// Without a trunk of its own, a call for help from an office shows the address of another one.
fn offices_with_routes(site: &Site) -> BTreeSet<OfficeId> {
    let has_route = |trunk: &&Trunk| site.emergency.iter().any(|it| it.trunk == trunk.id);
    let trunks = site.trunks.iter().filter(has_route);
    trunks.map(|trunk| trunk.office).collect()
}

#[cfg(test)]
mod tests;
