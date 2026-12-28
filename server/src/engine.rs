//! Keeps the call engine in line with the database.
//!
//! The database is always changed first. This loop then sends the whole office, and does not give
//! up until the engine uses it. Nothing has to be remembered about what changed.
//!
//! Calls do not need this connection. While it is gone, the engine uses the last office that it
//! was sent.

use std::{
    borrow::Cow,
    path::PathBuf,
    pin::pin,
    sync::Arc,
    time::{Duration, SystemTime},
};

use ::types::{DatabaseId, JournalId, Where, limits};
use link::{
    Allow, Broken, EngineStatus, Entry, Event, FrameError, LineStatus, Order, PROTOCOL, Reader,
    Unreadable,
};
use thiserror::Error;
use tokio::{
    io::{self, AsyncReadExt, AsyncWriteExt},
    net::{
        UnixStream,
        unix::{OwnedReadHalf, OwnedWriteHalf},
    },
    sync::{Notify, mpsc, watch},
    task::JoinHandle,
    time::{
        Instant, Interval, MissedTickBehavior, interval, interval_at, sleep, sleep_until, timeout,
        timeout_at,
    },
};
use tracing::{debug, info, warn};

use crate::{
    backoff::Backoff,
    complaints::Complaints,
    db::{CallsNow, Db, DbError, EngineSays, PhonesAt},
    mail::Caretaker,
    push::Reach,
    shut::{Gate, NO_FOLDER, Trial, Waits},
    site::{Facts, Names, describe, format_for},
    types::{DeviceId, DeviceKind, ExtensionNumber},
    voicemail::Voicemail,
    wake::WakeEvent,
};

mod aside;
mod heard;
mod journal;
mod wishes;

pub use self::aside::{InUse, SetAside, Told};
use self::{
    aside::{Relapses, Untold},
    journal::Incoming,
    wishes::{Wish, wishes},
};

/// More than can ring at once.
const WAITING_WAKES: usize = 1024;

/// What comes together of the journal is saved together. If this is much smaller, it takes long to
/// catch up after the server was away.
const READ_AT_ONCE: usize = 128 * 1024;

/// An engine that is lost three times within this time comes and goes.
const LOST_WITHIN: Duration = Duration::from_secs(60 * 60);

/// When the engine has not read yet what it was told before.
const ASK_AGAIN: Duration = Duration::from_millis(50);

#[derive(Debug, Clone)]
pub struct EngineTiming {
    /// How long a request waits for its change before it is told `applied: false`.
    pub wait: Duration,
    pub retry_first: Duration,
    pub retry_longest: Duration,
    /// How often the log says that a change is still waiting.
    pub remind_every: Duration,
    pub alive_every: Duration,
    /// After hearing nothing for so long, the engine counts as gone.
    pub silent_after: Duration,
    /// For the answer to a new site.
    pub answer_within: Duration,
    /// For the word that something about a message is done.
    pub done_within: Duration,
    /// How often the engine is asked how it is.
    pub ask_every: Duration,
    /// After running for so long with a site, the engine has not failed with it.
    pub settled_after: Duration,
    /// How long a site waits that the engine has come back without again and again, and how long
    /// after that.
    pub relapse_first: Duration,
    pub relapse_later: Duration,
    /// How long nothing of the journal is saved after that has failed.
    pub journal_again: Duration,
    /// When a mail says that the journal is not saved, and how often it says so.
    pub warn_after: Duration,
    pub warn_every: Duration,
}

impl Default for EngineTiming {
    fn default() -> Self {
        Self {
            wait: Duration::from_secs(3),
            retry_first: Duration::from_millis(500),
            retry_longest: Duration::from_secs(30),
            remind_every: Duration::from_secs(60),
            alive_every: limits::ALIVE_EVERY,
            silent_after: limits::SILENT_AFTER,
            answer_within: Duration::from_secs(10),
            done_within: wishes::DONE_WITHIN,
            ask_every: Duration::from_secs(10),
            settled_after: Duration::from_secs(60),
            relapse_first: Duration::from_secs(10 * 60),
            relapse_later: Duration::from_secs(60 * 60),
            journal_again: Duration::from_secs(60),
            warn_after: Duration::from_secs(3 * 60),
            warn_every: Duration::from_secs(24 * 60 * 60),
        }
    }
}

/// Why the engine does not have the latest changes.
#[derive(Debug, Error)]
enum Trouble {
    #[error("{0}")]
    Db(#[from] DbError),
    #[error("{0}")]
    Unreachable(io::Error),
    #[error("it closed the connection")]
    Gone,
    #[error(
        "it closed the connection without a word. It lets only the user {0} in, and this server \
         runs as another one"
    )]
    WrongUser(u32),
    #[error(
        "it closed the connection without a word. It takes only one server at a time, so another \
         one may be connected"
    )]
    AnotherServer,
    #[error("it speaks version {0} of the messages, and this server version {PROTOCOL}")]
    OtherVersion(u16),
    #[error("it says nothing")]
    Silent,
    #[error("it does not follow the protocol: {0}")]
    Nonsense(String),
    #[error("it reads the formats {0:?} of a site, and none that this server writes")]
    Formats(Vec<u16>),
    #[error("it has the site of another database")]
    OtherDatabase,
    #[error("it refused {}: {}", .0.row, .0.rule)]
    Refused(Broken),
    /// Something in the database is wrong that cannot be left out.
    #[error("it gets no site, because {} is not right: {}", .0.row, .0.rule)]
    Unusable(Broken),
    #[error("the site cannot be sent: {0}")]
    Write(FrameError),
    #[error("it has failed with this site at every start, and has set it aside")]
    SetAside(InUse),
    #[error("it was given this site more than once, and came back without it each time")]
    GoesBack(InUse, Instant),
    #[error("it has to send its journal again, because that could not be saved")]
    JournalNotSaved,
    #[error("it knows a newer site than this database, and gets none. {NO_FOLDER}")]
    NoFolder,
    #[error("it knows a newer site than this database, so that is an older copy, and waits")]
    OlderCopy,
}

impl From<FrameError> for Trouble {
    fn from(error: FrameError) -> Self {
        Self::Nonsense(error.to_string())
    }
}

impl Trouble {
    /// Why the two cannot work together. `None` if they do, and something else is wrong.
    fn kind(&self) -> Option<&'static str> {
        Some(match self {
            Self::Unreachable(_) | Self::Gone => "unreachable",
            Self::Silent => "silent",
            Self::WrongUser(_) => "wrong_user",
            Self::AnotherServer => "another_server",
            Self::OtherVersion(_) | Self::Formats(_) => "other_version",
            Self::OtherDatabase => "other_database",
            Self::Nonsense(_) => "unknown",
            Self::Db(_)
            | Self::Refused(_)
            | Self::Unusable(_)
            | Self::Write(_)
            | Self::SetAside(_)
            | Self::GoesBack(..)
            | Self::JournalNotSaved
            | Self::NoFolder
            | Self::OlderCopy => return None,
        })
    }

    /// For the admin. The log has the details.
    fn reason(&self) -> Cow<'static, str> {
        Cow::Borrowed(match self {
            Self::Db(DbError::LastRevision) => {
                "The call engine names a change with a number that cannot be right, and no later \
                 one can follow it. Ask whoever runs the server to restore a backup."
            }
            Self::Db(DbError::Held) => {
                "Another program holds the server's database, for example to copy it. The server \
                 goes on by itself when that has ended."
            }
            Self::Db(_) => {
                "The server's database could not be read or changed. The server's log has the \
                 details."
            }
            Self::Unreachable(_) | Self::Gone => "The call engine cannot be reached.",
            Self::Silent => "The call engine does not answer.",
            Self::WrongUser(_) | Self::AnotherServer => {
                "The call engine does not let this server in. The server's log has the details."
            }
            Self::Nonsense(_) | Self::Write(_) | Self::JournalNotSaved => {
                "Something went wrong. The server's log has the details."
            }
            Self::OtherVersion(_) | Self::Formats(_) => {
                "The call engine and this server do not understand each other. Update both to the \
                 same release."
            }
            Self::OtherDatabase => {
                "The call engine has the phones of another database, and keeps them. Restore the \
                 database from a backup. To lose those phones and start afresh, set \
                 RUSTERISK_START_EMPTY=yes for one start."
            }
            Self::SetAside(InUse::Previous) => {
                "The call engine has failed with the last change at every start, so it uses what \
                 was set before. A phone that was removed since then may work again. Change \
                 something, or try it again."
            }
            Self::SetAside(InUse::EmergencyOnly) => {
                "The call engine has failed with this site at every start, so it works with only \
                 a part of what was set before. Nobody can make or take calls in the app or in a \
                 browser, and desk phones may not work. It may not try again by itself. Change \
                 something, or have it tried again now."
            }
            Self::GoesBack(InUse::Previous, _) => {
                "The call engine keeps going back to an older configuration, so a phone that was \
                 removed since then may work again. Its disk may be full or broken. After a while \
                 it gets the newest one again. Change something, or try it again now."
            }
            Self::GoesBack(InUse::EmergencyOnly, _) => {
                "The call engine keeps going back to an older configuration, and works with only a \
                 part of that. Nobody can make or take calls in the app or in a browser, and desk \
                 phones may not work. Its disk may be full or broken. After a while it gets the \
                 newest one again. Change something, or try it again now."
            }
            Self::NoFolder => {
                return format!(
                    "The call engine knows newer changes than this server. {NO_FOLDER}"
                )
                .into();
            }
            Self::OlderCopy => Waits::OlderCopy.text(),
            Self::Unusable(Broken { row, rule }) => {
                return format!(
                    "The call engine gets no changes, because {row} in the server's database is \
                     not right: {rule} Ask whoever runs the server to repair it."
                )
                .into();
            }
            Self::Refused(Broken { row, rule }) => {
                return format!("The call engine refused the changes, because of {row}: {rule}")
                    .into();
            }
        })
    }
}

const TELLING: &str = "The call engine is being told now.";
const NOT_SAVED: &str = "The call engine uses the changes, but cannot save them to its disk. If it \
                         restarts, removed phones may work again until this server reaches it.";

/// What the engine says of the lines.
#[derive(Debug, Clone, Default)]
pub struct LinesNow {
    pub lines: Vec<LineStatus>,
    /// Of all calls to the outside in the last 24 hours together.
    pub minutes: u32,
}

/// Changes are counted. One is in effect once the count that was applied reaches it.
#[derive(Debug)]
struct Progress {
    link: Link,
    link_trouble: Option<LinkTrouble>,
    /// When the engine was lost last, with the newest one first.
    lost: [Option<Instant>; 3],
    wanted: u64,
    tried: u64,
    applied: u64,
    /// When the oldest change that is still waiting was made.
    since: SystemTime,
    reason: Option<Cow<'static, str>>,
    /// Since when the engine uses a site that is not on its disk.
    unsaved_since: Option<SystemTime>,
    reach: Reach,
    problems: Vec<Broken>,
    set_aside: Option<SetAside>,
    /// What the engine has said when it was connected. `None` while it is not.
    uses_lines: Option<bool>,
    /// Of the site that the engine has taken last. `None` while it is not connected.
    revision: Option<u64>,
    /// What the engine has said last on this connection, and when it was asked for that.
    status: Option<(Box<EngineStatus>, Instant)>,
    /// Whether the last entries of the engine's journal could not be saved.
    journal_fails: bool,
}

impl Progress {
    fn new(reach: Reach) -> Self {
        Self {
            link: Link::new(false),
            link_trouble: None,
            lost: [None; 3],
            wanted: 1,
            tried: 0,
            applied: 0,
            since: SystemTime::now(),
            reason: None,
            unsaved_since: None,
            reach,
            problems: Vec::new(),
            set_aside: None,
            uses_lines: None,
            revision: None,
            status: None,
            journal_fails: false,
        }
    }

    /// The time goes on from the last change, whatever happens again.
    fn set_link(&mut self, is_up: bool) {
        if self.link.is_up != is_up {
            self.link = Link::new(is_up);
        }
    }

    fn end(&mut self, trouble: &Trouble) {
        // Where there is no kind, this server has ended the connection itself.
        if self.link.is_up && trouble.kind().is_some() {
            let [newest, second, _] = self.lost;
            self.lost = [Some(Instant::now()), newest, second];
        }
        self.set_link(false);
        self.uses_lines = None;
        self.revision = None;
        self.status = None;
    }

    fn want(&mut self) -> u64 {
        if self.applied == self.wanted {
            self.since = SystemTime::now();
        }
        self.wanted += 1;
        self.wanted
    }
}

/// A change that the engine does not have yet, or not on its disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub since: SystemTime,
    pub reason: Cow<'static, str>,
    /// Only the disk of the engine is missing.
    pub is_in_use: bool,
}

/// Why this server and the engine do not work together, whether or not a change waits for that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkTrouble {
    pub kind: &'static str,
    pub reason: Cow<'static, str>,
}

/// What a try to reach the engine has shown of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sign {
    Nothing,
    /// Something is there. It can also be an engine that ends while it starts.
    Unsure,
    /// It has greeted, so it is only this server that it does not work with.
    Runs,
}

impl LinkTrouble {
    pub fn sign(&self) -> Sign {
        match self.kind {
            "unreachable" | "silent" => Sign::Nothing,
            "other_version" | "other_database" => Sign::Runs,
            _ => Sign::Unsure,
        }
    }
}

/// Whether the engine is there, and since when that has been so without a break.
#[derive(Debug, Clone, Copy)]
pub struct Link {
    pub is_up: bool,
    pub since: SystemTime,
    began: Instant,
}

impl Link {
    fn new(is_up: bool) -> Self {
        Self {
            is_up,
            since: SystemTime::now(),
            began: Instant::now(),
        }
    }

    pub fn lasts(&self) -> Duration {
        self.began.elapsed()
    }
}

/// How things are, for whoever wants to replace the engine or this server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    /// For how long the engine has been gone. `None` while it is there.
    pub away: Option<Duration>,
    /// Whether it uses the site with every change.
    pub has_site: bool,
    /// What it has said about calls last, on this connection.
    pub legs: Option<Legs>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Legs {
    pub asked: Instant,
    /// Of ordinary calls, and of calls to emergency services.
    pub ordinary: u16,
    pub emergency: u16,
}

/// Where the engine is, and what it is told besides what is in the database.
#[derive(Clone)]
pub struct EngineSettings {
    pub socket: PathBuf,
    /// Whom the engine lets in: `limits::SERVER_USER`, except in tests.
    pub user: u32,
    pub facts: Facts,
    /// Whoever started this service agrees that the engine loses the phones it has.
    pub start_empty: bool,
    /// Who gets a mail when phones do not work as they should.
    pub caretaker: Option<Caretaker>,
    pub gate: Gate,
    /// Told when a caller has left a message.
    pub messages: Arc<Voicemail>,
}

/// Asks for changes to be applied. All copies talk to the same loop.
#[derive(Clone)]
pub struct Engine {
    progress: Arc<watch::Sender<Progress>>,
    /// Somebody wants to know now how things are.
    look: Arc<Notify>,
    wishes: mpsc::Sender<Wish>,
    wait: Duration,
    done_within: Duration,
    zone: Box<str>,
}

impl Engine {
    /// The time zone of the site, as the engine is told it.
    pub fn zone(&self) -> &str {
        &self.zone
    }

    /// The calls for which phones have to be woken come out of the second one.
    pub fn start(
        db: Db,
        settings: EngineSettings,
        timing: EngineTiming,
    ) -> (Self, mpsc::Receiver<WakeEvent>, JoinHandle<()>) {
        let progress = Arc::new(watch::Sender::new(Progress::new(settings.facts.reach)));
        let look = Arc::<Notify>::default();
        let (wish, wishes) = wishes();
        let engine = Self {
            progress: progress.clone(),
            look: look.clone(),
            wishes: wish,
            done_within: timing.done_within,
            wait: timing.wait,
            zone: settings.facts.zone.clone(),
        };
        let (wakes, wake_events) = mpsc::channel(WAITING_WAKES);
        let worker = Worker {
            db,
            settings,
            backoff: Backoff::new(timing.retry_first, timing.retry_longest),
            timing,
            progress,
            look,
            wishes,
            wakes,
            tried_at: Instant::now(),
            in_use: None,
            refused: Vec::new(),
            names: Names::default(),
            untold: None,
            relapses: Relapses::default(),
            settles: None,
            journal_rests: None,
            last_warning: None,
            complaints: Complaints::default(),
        };
        (engine, wake_events, tokio::spawn(worker.run()))
    }

    /// Call this after every change to the database. Says whether the engine uses it. When it does
    /// not, the loop keeps trying.
    pub async fn apply(&self) -> bool {
        self.apply_with(&[]).await
    }

    /// The same for what was added to this extension or changed in it, and for a new phone of it.
    /// An engine that does not like it gets the site without it, and then does not use it.
    pub async fn apply_to(&self, number: &ExtensionNumber, device: Option<&DeviceId>) -> bool {
        let mut rows = vec![format!("extension {number}")];
        rows.extend(device.map(|device| format!("device {device}")));
        self.apply_with(&rows).await
    }

    /// The same for these rows, as `site` names them.
    pub async fn apply_with(&self, rows: &[String]) -> bool {
        let mut mine = 0;
        self.progress.send_modify(|progress| mine = progress.want());
        let mut progress = self.progress.subscribe();
        let tried = timeout(self.wait, progress.wait_for(|p| p.tried >= mine)).await;
        let Ok(Ok(progress)) = tried else {
            return false;
        };
        let is_left_out = |row: &String| progress.problems.iter().any(|p| *p.row == **row);
        progress.applied >= mine && !rows.iter().any(is_left_out)
    }

    /// The same for a change that nobody has to wait for, such as that a phone can be woken.
    pub fn update(&self) {
        self.progress.send_modify(|progress| {
            progress.want();
        });
    }

    /// Call this when it is known whose phones a push can reach.
    pub fn set_reach(&self, reach: Reach) {
        self.progress.send_if_modified(|progress| {
            let is_new = progress.reach != reach;
            if is_new {
                progress.reach = reach;
                progress.want();
            }
            is_new
        });
    }

    pub fn is_connected(&self) -> bool {
        self.link().is_up
    }

    pub fn link(&self) -> Link {
        self.progress.borrow().link
    }

    /// Whether it is lost again and again, however long it is there in between.
    pub fn comes_and_goes(&self) -> bool {
        let [.., oldest] = self.progress.borrow().lost;
        oldest.is_some_and(|at| at.elapsed() < LOST_WITHIN)
    }

    /// How things are now. The engine is asked at once how it is, or called at once if it is gone,
    /// so whoever looks again a moment later knows more.
    pub fn look(&self) -> Look {
        self.look.notify_one();
        let progress = self.progress.borrow();
        let legs = progress.status.as_ref().map(|(status, asked)| Legs {
            asked: *asked,
            ordinary: status.legs,
            emergency: status.emergency_legs,
        });
        Look {
            away: (!progress.link.is_up).then(|| progress.link.lasts()),
            has_site: progress.link.is_up && progress.applied == progress.wanted,
            legs,
        }
    }

    /// Whether the engine is there and goes by the newest site of this database.
    pub fn has_site(&self) -> bool {
        let progress = self.progress.borrow();
        progress.link.is_up && progress.applied == progress.wanted
    }

    pub fn link_trouble(&self) -> Option<LinkTrouble> {
        self.progress.borrow().link_trouble.clone()
    }

    pub fn pending(&self) -> Option<Pending> {
        let progress = self.progress.borrow();
        if progress.applied < progress.wanted {
            return Some(Pending {
                since: progress.since,
                reason: progress.reason.clone().unwrap_or(TELLING.into()),
                is_in_use: false,
            });
        }
        progress.unsaved_since.map(|since| Pending {
            since,
            reason: NOT_SAVED.into(),
            is_in_use: true,
        })
    }

    /// What was left out of the site that was sent last, and why.
    pub fn problems(&self) -> Vec<Broken> {
        self.progress.borrow().problems.clone()
    }

    /// Whether the engine has failed with the site that it should have.
    pub fn set_aside(&self) -> Option<SetAside> {
        self.progress.borrow().set_aside
    }

    /// Whether it makes and takes calls on lines. `None` while nobody knows.
    pub fn uses_lines(&self) -> Option<bool> {
        self.progress.borrow().uses_lines
    }

    /// Whether callers can leave messages. `None` while nobody knows.
    pub fn takes_messages(&self) -> Option<bool> {
        let progress = self.progress.borrow();
        let status = progress.status.as_ref();
        status.map(|(status, _)| status.takes_messages)
    }

    /// What the engine says about itself, unless it is gone or was not asked yet.
    pub fn status(&self) -> Option<Box<EngineStatus>> {
        let progress = self.progress.borrow();
        progress.status.as_ref().map(|(status, _)| status.clone())
    }

    /// How the lines are. `None` if the engine uses none, or if nobody knows: what it has said before
    /// it had the newest change can be about another provider.
    pub fn lines(&self) -> Option<LinesNow> {
        let progress = self.progress.borrow();
        let (status, _) = progress.status.as_ref()?;
        let is_new = progress.applied == progress.wanted
            && progress.revision == Some(status.revision)
            && progress.uses_lines == Some(true);
        is_new.then(|| LinesNow {
            lines: status.lines.clone(),
            minutes: status.minutes,
        })
    }

    /// What a change to lines or offices goes by.
    pub fn says(&self) -> EngineSays {
        let calls = match (self.uses_lines(), self.lines()) {
            (Some(false), _) => CallsNow::NoLines,
            (_, None) => CallsNow::NotKnown,
            (_, Some(now)) => {
                let calls = now.lines.iter().map(|line| (line.trunk, line.calls));
                CallsNow::On(calls.collect())
            }
        };
        EngineSays {
            phones_at: self.phones_at(),
            calls,
        }
    }

    /// Where those are that are signed in from our own networks. Nothing while nobody knows. An
    /// address that the front has said is not among them, because it says nothing about an office.
    fn phones_at(&self) -> PhonesAt {
        let progress = self.progress.borrow();
        let phones = progress
            .status
            .iter()
            .flat_map(|(status, _)| &status.phones);
        let direct = phones.filter_map(|phone| match phone.address {
            Where::Direct(address) => Some((phone.device.to_string(), address)),
            Where::Front(_) => None,
        });
        direct.collect()
    }

    /// Those that are signed in over an encrypted connection. `None` if nobody knows.
    pub fn encrypted_phones(&self) -> Option<Vec<DeviceId>> {
        let progress = self.progress.borrow();
        let (status, _) = progress.status.as_ref()?;
        let encrypted = status.phones.iter();
        let encrypted = encrypted.filter(|phone| phone.address.is_encrypted());
        Some(encrypted.map(|phone| phone.device.clone()).collect())
    }

    /// Nothing of the journal is lost when this is false. The engine keeps it until it is saved.
    pub fn saves_journal(&self) -> bool {
        !self.progress.borrow().journal_fails
    }

    /// Calls `send` when nothing of the journal could be saved for a while, and then again and
    /// again for as long as that lasts. It says whether it has reached somebody.
    pub async fn warn_of_journal<F>(self, timing: EngineTiming, send: impl Fn() -> F)
    where
        F: Future<Output = bool>,
    {
        let mut progress = self.progress.subscribe();
        // Cannot fail: this has a sender too.
        while progress.wait_for(|now| now.journal_fails).await.is_ok() {
            let is_over = progress.wait_for(|now| !now.journal_fails);
            let is_over = timeout(timing.warn_after, is_over).await.is_ok();
            if !is_over && send().await {
                sleep(timing.warn_every).await;
            }
        }
    }
}

#[cfg(test)]
impl Engine {
    /// Without a loop, so that a test says how things are.
    pub fn for_tests() -> Self {
        Self {
            progress: Arc::new(watch::Sender::new(Progress::new(Reach::default()))),
            look: Arc::default(),
            wishes: wishes().0,
            wait: Duration::ZERO,
            done_within: Duration::ZERO,
            zone: "UTC".into(),
        }
    }

    /// It has been like this for so long.
    pub fn has_link(&self, is_up: bool, lasts: Duration) {
        let link = Link {
            is_up,
            since: SystemTime::now() - lasts,
            began: Instant::now() - lasts,
        };
        self.progress.send_modify(|progress| progress.link = link);
    }

    /// Three times, and the first of them so long ago.
    pub fn was_lost(&self, ago: Duration) {
        let now = Instant::now();
        self.progress
            .send_modify(|progress| progress.lost = [Some(now), Some(now), Some(now - ago)]);
    }

    pub fn has_trouble(&self, kind: impl Into<Option<&'static str>>) {
        let trouble = kind.into().map(|kind| LinkTrouble {
            kind,
            reason: "Something is wrong.".into(),
        });
        self.progress
            .send_modify(|progress| progress.link_trouble = trouble);
    }

    /// These are signed in. It uses no lines.
    pub fn has_phones(&self, phones: Vec<link::PhoneStatus>) {
        self.has_status(false, phones, Vec::new());
    }

    /// It has the newest change, and uses these lines.
    pub fn has_lines(&self, lines: Vec<LineStatus>) {
        self.has_status(true, Vec::new(), lines);
    }

    fn has_status(&self, uses_lines: bool, phones: Vec<link::PhoneStatus>, lines: Vec<LineStatus>) {
        let status = EngineStatus {
            version: "0.1.0".into(),
            revision: 1,
            saved: true,
            takes_apps: false,
            takes_messages: false,
            legs: 0,
            emergency_legs: 0,
            memory_kb: 0,
            processor_ms: 0,
            phones,
            lines,
            offices: Vec::new(),
            minutes: 0,
            overseas_minutes: 0,
            dropped: Vec::new(),
            warnings: Vec::new(),
        };
        self.progress.send_modify(|progress| {
            progress.applied = progress.wanted;
            progress.uses_lines = Some(uses_lines);
            progress.revision = Some(status.revision);
            progress.status = Some((Box::new(status), Instant::now()));
        });
    }
}

struct Worker {
    db: Db,
    settings: EngineSettings,
    timing: EngineTiming,
    progress: Arc<watch::Sender<Progress>>,
    look: Arc<Notify>,
    wishes: mpsc::Receiver<Wish>,
    wakes: mpsc::Sender<WakeEvent>,
    backoff: Backoff,
    /// When the last try to give the engine everything began.
    tried_at: Instant,
    /// What the engine said last that it uses.
    in_use: Option<SiteId>,
    /// Rows that the engine did not take, since the last change.
    refused: Vec<Broken>,
    /// Of what is in the last site.
    names: Names,
    untold: Option<Untold>,
    relapses: Relapses,
    /// When the site that is in use has worked for long enough.
    settles: Option<Instant>,
    /// Something of the journal could not be saved, and until then nothing else is. Then the
    /// connection ends, so that all of it comes again.
    journal_rests: Option<Instant>,
    last_warning: Option<Instant>,
    complaints: Complaints,
}

/// What it takes that the engine uses the site.
enum Step {
    Send(SiteId, Order),
    /// It does so already.
    Nothing(SiteId),
}

/// A site that the engine has not answered yet.
struct Asked {
    target: u64,
    id: SiteId,
    until: Instant,
}

/// Says which site this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SiteId {
    database: DatabaseId,
    revision: u64,
}

/// What the engine said about itself.
struct Greeting {
    formats: Vec<u16>,
    database: Option<DatabaseId>,
    revision: u64,
    set_aside: Option<u64>,
    journal: JournalId,
    /// Whether it makes and takes calls on lines. Until it says so, no line is in its site.
    uses_lines: bool,
}

impl Greeting {
    /// In the place of a site that it has set aside.
    fn uses(&self) -> InUse {
        match self.revision {
            0 => InUse::EmergencyOnly,
            _ => InUse::Previous,
        }
    }
}

/// From the first word of the engine on.
struct Connection {
    wire: Wire,
    began: Instant,
    alive: Interval,
    ask: Interval,
    /// When the engine was asked how it is, and has not answered yet.
    asked_status: Option<Instant>,
    /// When the engine has said something last.
    heard: Instant,
    /// The engine answers one site before it gets the next, so they cannot pile up.
    asked: Option<Asked>,
    /// The same for what somebody wants done with a message.
    wishes: wishes::Asked,
}

impl Connection {
    fn new(wire: Wire, timing: &EngineTiming) -> Self {
        let now = Instant::now();
        let mut alive = interval_at(now + timing.alive_every, timing.alive_every);
        alive.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut ask = interval(timing.ask_every);
        ask.set_missed_tick_behavior(MissedTickBehavior::Delay);
        Self {
            wire,
            began: now,
            alive,
            ask,
            asked_status: None,
            heard: now,
            asked: None,
            wishes: wishes::Asked::default(),
        }
    }

    /// Waits for the database, which can take longer than the engine waits for a word of this
    /// server.
    async fn during<T>(&mut self, work: impl Future<Output = T>) -> T {
        let mut work = pin!(work);
        // What was begun is done to its end. Whoever reads next sees that nobody is there.
        let mut is_gone = false;
        loop {
            tokio::select! {
                done = &mut work => return done,
                _ = self.alive.tick(), if !is_gone => is_gone = self.wire.stay_alive().is_err(),
                written = self.wire.output.write_some(), if !is_gone && self.wire.is_writing() => {
                    is_gone = written.is_err();
                }
            }
        }
    }
}

impl Worker {
    /// Runs until it is stopped from outside.
    async fn run(mut self) {
        let mut changes = self.progress.subscribe();
        loop {
            let target = changes.borrow_and_update().wanted;
            self.tried_at = Instant::now();
            let trouble = self.talk().await;
            self.progress.send_modify(|progress| {
                progress.end(&trouble);
            });
            self.settles = None;
            let again = self.failed(target, &trouble);
            let changed = changes.wait_for(|progress| progress.wanted > progress.tried);
            tokio::select! {
                // Cannot fail: this task holds a sender too. A new change does not wait. One that
                // came during the connection does not either, as that may have ended for another
                // reason.
                _ = timeout_at(again, changed) => {}
                () = self.look.notified() => {}
            }
        }
    }

    /// One connection, from its beginning to its end.
    async fn talk(&mut self) -> Trouble {
        let mut wire = match self.connect().await {
            Ok(wire) => wire,
            Err(trouble) => return trouble,
        };
        let greeting = match timeout(self.timing.silent_after, wire.greeting()).await {
            Ok(Ok(greeting)) => greeting,
            Ok(Err(Trouble::Gone)) => return self.why_not_let_in(),
            Ok(Err(trouble)) => return trouble,
            Err(_) => return Trouble::Silent,
        };
        let mut connection = Connection::new(wire, &self.timing);
        // If this cannot be read, all of it comes again, and nothing of that is saved twice.
        let seen = connection.during(self.db.journal_seen(greeting.journal));
        let seen = seen.await.unwrap_or_default();
        let hello = Order::Hello {
            protocol: PROTOCOL,
            journal: Some(greeting.journal),
            calls_seen: seen.calls,
            emergency_seen: seen.emergency,
            lines_seen: seen.lines,
        };
        if let Err(error) = connection.wire.send(&hello) {
            return error.into();
        }
        self.notice(&greeting);
        match self.keep_in_line(connection, greeting).await {
            Ok(never) => match never {},
            Err(trouble) => trouble,
        }
    }

    /// The engine has closed the connection without a word.
    fn why_not_let_in(&self) -> Trouble {
        // The kernel tells the engine who connects, and tells it here as well.
        let own = UnixStream::pair().and_then(|(one, _other)| one.peer_cred());
        match own {
            Ok(own) if own.uid() != self.settings.user => Trouble::WrongUser(self.settings.user),
            _ => Trouble::AnotherServer,
        }
    }

    async fn connect(&self) -> Result<Wire, Trouble> {
        let connect = UnixStream::connect(&self.settings.socket);
        match timeout(self.timing.silent_after, connect).await {
            Ok(Ok(stream)) => Ok(Wire::new(stream)),
            Ok(Err(error)) => Err(Trouble::Unreachable(error)),
            Err(_) => Err(Trouble::Silent),
        }
    }

    /// The engine may have been replaced, or have lost what it was told. Another one may take what
    /// the last one refused.
    fn notice(&mut self, greeting: &Greeting) {
        let is_same = self.in_use.is_some_and(|site| {
            greeting.database == Some(site.database) && greeting.revision == site.revision
        });
        self.relapses.comes_back(greeting, &self.timing);
        self.settles = is_same.then(|| Instant::now() + self.timing.settled_after);
        let has_it = is_same && self.refused.is_empty();
        self.refused.clear();
        let mut is_waiting = false;
        self.progress.send_modify(|progress| {
            progress.set_link(true);
            progress.link_trouble = None;
            progress.uses_lines = Some(greeting.uses_lines);
            if !has_it && progress.applied == progress.wanted {
                progress.want();
            }
            is_waiting = progress.applied < progress.wanted;
        });
        // The engine may be gone because of what is waiting.
        if !is_waiting {
            self.backoff.reset();
        }
        info!("connected to the call engine");
    }

    async fn keep_in_line(
        &mut self,
        mut connection: Connection,
        mut greeting: Greeting,
    ) -> Result<std::convert::Infallible, Trouble> {
        let mut changes = self.progress.subscribe();
        // The last change that was sent, and when to send it again.
        let mut sent = self.progress.borrow().applied;
        let mut again: Option<Instant> = None;
        let look = self.look.clone();
        let mut incoming = Incoming::new(greeting.journal);
        // If that is over, nothing is missing that comes on this connection.
        self.journal_rests = self.journal_rests.filter(|until| *until > Instant::now());
        loop {
            let target = changes.borrow_and_update().wanted;
            let is_due = target > sent || again.is_some_and(|again| again <= Instant::now());
            if connection.asked.is_none() && is_due {
                if target > sent {
                    self.refused.clear();
                }
                (sent, again) = (target, None);
                self.tried_at = Instant::now();
                let step = connection.during(self.next_step(&greeting)).await;
                let step = step.and_then(|step| {
                    if let Step::Send(_, order) = &step {
                        connection.wire.send(order).map_err(Trouble::Write)?;
                    }
                    Ok(step)
                });
                match step {
                    Ok(Step::Send(id, _)) => {
                        self.relapses.gets(id.revision);
                        let until = Instant::now() + self.timing.answer_within;
                        connection.asked = Some(Asked { target, id, until });
                    }
                    Ok(Step::Nothing(id)) => self.applied(target, id, true),
                    // The connection is still good for waking phones.
                    Err(trouble) => {
                        let next = self.failed(target, &trouble);
                        again = match trouble {
                            Trouble::SetAside(_) => None,
                            Trouble::GoesBack(_, until) => Some(until),
                            _ => Some(next),
                        };
                    }
                }
            }
            if incoming.is_due(connection.wire.has_message()?) {
                connection.during(self.save_journal(&mut incoming)).await;
            }
            if !connection.wire.is_writing() {
                for (store, seq) in incoming.saved.drain(..) {
                    connection.wire.send(&Order::Seen { store, seq })?;
                }
            }
            let is_free = connection.asked.is_none();
            let answer = connection.asked.as_ref().map(|asked| asked.until);
            let message = tokio::select! {
                // The engine is not silent if something of it is waiting here to be read.
                biased;
                _ = connection.alive.tick() => {
                    connection.wire.stay_alive()?;
                    continue;
                }
                _ = connection.ask.tick() => {
                    if connection.wire.is_writing() {
                        connection.ask.reset_after(ASK_AGAIN);
                    } else {
                        connection.wire.send(&Order::Status)?;
                        connection.asked_status.get_or_insert_with(Instant::now);
                    }
                    continue;
                }
                // One question at a time. Whoever looks does so again.
                () = look.notified(), if connection.asked_status.is_none() => {
                    connection.ask.reset_immediately();
                    continue;
                }
                Some(wish) = self.wishes.recv(),
                    if connection.wishes.is_free() && !connection.wire.is_writing() =>
                {
                    if let Some(order) = connection.wishes.ask(wish) {
                        connection.wire.send(&order)?;
                    }
                    continue;
                }
                () = until(self.journal_rests) => return Err(Trouble::JournalNotSaved),
                message = connection.wire.next() => message?,
                () = sleep_until(connection.heard + self.timing.silent_after) => {
                    return Err(Trouble::Silent);
                }
                () = until(answer) => return Err(Trouble::Silent),
                () = until(again), if is_free => continue,
                // Cannot fail: this task holds a sender too.
                _ = changes.wait_for(|progress| progress.wanted > sent), if is_free => continue,
            };
            connection.heard = Instant::now();
            let is_left = |entry: &Entry| matches!(entry, Entry::MessageLeft { .. });
            if matches!(&message, Ok(Event::Journal { entry, .. }) if is_left(entry)) {
                self.settings.messages.look_soon();
            }
            let Some(message) = incoming.add(message, self.journal_rests.is_some()) else {
                continue;
            };
            if let Ok(Event::Done { request, failed }) = message {
                connection.wishes.done(request, failed);
                continue;
            }
            let uses = match &message {
                Ok(Event::Status(status)) => Some((status.revision, status.saved)),
                _ => None,
            };
            // One that nobody has asked for counts as old.
            let asked_status = uses.and_then(|_| connection.asked_status.take());
            let asked_status = asked_status.unwrap_or(connection.began);
            let answer = self.take(message, &connection.asked, asked_status);
            if let Some((revision, is_saved)) = uses {
                if is_free && greeting.revision != revision {
                    greeting.revision = revision;
                    // The engine has tried by itself whether one works after all.
                    if self.progress.borrow().set_aside.is_some() {
                        again = Some(Instant::now());
                    }
                }
                if self.has_everything(revision) {
                    self.is_saved(is_saved);
                }
                connection.during(self.look_at_status()).await;
            }
            if let Some(answer) = answer
                && let Some(asked) = connection.asked.take()
            {
                match answer {
                    Ok(is_saved) => {
                        // The next site can go before it says how it is, and must not say once
                        // more what was meant only for this one.
                        greeting.revision = asked.id.revision;
                        self.applied(asked.target, asked.id, is_saved);
                    }
                    Err(why) => again = self.refused(asked.target, why),
                }
            }
        }
    }

    async fn next_step(&mut self, to: &Greeting) -> Result<Step, Trouble> {
        if format_for(&to.formats).is_none() {
            return Err(Trouble::Formats(to.formats.clone()));
        }
        let start_empty = self.settings.start_empty;
        let database = self.db.name().await?;
        if to.database.is_some_and(|theirs| theirs != database) && !start_empty {
            return Err(Trouble::OtherDatabase);
        }
        let highest = to.revision.max(to.set_aside.unwrap_or_default());
        // One that no other can follow says only that the data of the engine is damaged.
        if to.database == Some(database) && highest < limits::LAST_REVISION {
            self.take_over(highest).await?;
        }
        let waits = self.settings.gate.waits().is_some();
        if !waits && self.db.older_copy().await?.is_some() {
            self.settings.gate.older_copy_found();
            return Err(Trouble::OlderCopy);
        }
        let mut stored = self.db.stored().await?;
        if waits {
            // Desk phones have to reach emergency services. An app could be anywhere by now.
            for extension in &mut stored.extensions {
                extension.devices.retain(|it| it.kind == DeviceKind::Desk);
            }
        }
        let facts = Facts {
            reach: self.progress.borrow().reach,
            uses_lines: to.uses_lines,
            ..self.settings.facts.clone()
        };
        let removed = stored.route_removed;
        let allow = Allow {
            // Somebody has removed them all, or they wait. If they were only left out, it is an
            // accident.
            remove_all_phones: start_empty || waits || !stored.has_phones,
            other_database: start_empty,
            // One that uses none gets a site without them, so without routes. It can have kept one
            // with a route from a release that used them, and would then refuse every change. That
            // the data waits is no reason: if the copy has fewer routes, the engine keeps its site.
            remove_emergency: start_empty || !to.uses_lines || removed.is_new_for(to.revision),
        };
        let mut described = describe(database, stored, &facts);
        // What is wrong with the site as a whole can come from the settings. The engine says that.
        let unusable = described.unusable.iter().find(|row| &*row.row != "site");
        if let Some(row) = unusable.cloned() {
            described.unusable.append(&mut described.left_out);
            self.tell_problems(described.unusable);
            return Err(Trouble::Unusable(row));
        }
        let has_passwords = described.open_passwords(self.db.vault());
        if has_passwords {
            self.db.passwords_are_there().await?;
        }
        // The number is for what the engine should have, whatever it does not like of it.
        let content = described.content().map_err(FrameError::Write);
        let content = content.map_err(Trouble::Write)?;
        let known = (to.revision, to.set_aside);
        let revision = self.db.revision_of(&content, removed, known.0, known.1);
        let revision = revision.await?;
        described.leave_out(&self.refused);
        self.names = described.names;
        self.tell_problems(described.left_out);
        let id = SiteId { database, revision };
        if to.set_aside == Some(revision) {
            if to.revision == revision {
                // The engine has tried it by itself.
                return Ok(Step::Nothing(id));
            }
            self.is_set_aside(revision, to.uses(), None).await;
            return Err(Trouble::SetAside(to.uses()));
        }
        if to.revision < revision
            && let Some(until) = self.relapses.hold(revision)
        {
            self.is_set_aside(revision, to.uses(), Some(until)).await;
            return Err(Trouble::GoesBack(to.uses(), until));
        }
        if !has_passwords && let Err(problem) = self.db.passwords_are_missing().await {
            // Phones do not wait for that. The password then comes with the next change.
            warn!(%problem, "cannot save that a line was sent without its password");
        }
        described.site.revision = revision;
        let site = Box::new(described.site);
        Ok(Step::Send(id, Order::Apply { site, allow }))
    }

    /// If this database has never given the highest revision that the engine names, it is an older
    /// copy, and what was removed since then is back. While an update is being tried, nobody has
    /// removed anything.
    async fn take_over(&self, highest: u64) -> Result<(), Trouble> {
        if self.db.has_given(highest).await? {
            return Ok(());
        }
        let is_older_copy = match self.settings.gate.trial().await {
            Trial::Off => true,
            Trial::On(_) => false,
            Trial::NoFolder => return Err(Trouble::NoFolder),
        };
        Ok(self.db.take_over(highest, is_older_copy).await?)
    }

    fn tell_problems(&self, problems: Vec<Broken>) {
        self.progress.send_if_modified(|progress| {
            for new in problems.iter().filter(|p| !progress.problems.contains(p)) {
                warn!(row = %new.row, rule = %new.rule, "something in the database is not right");
            }
            let is_new = progress.problems != problems;
            progress.problems = problems;
            is_new
        });
    }

    /// Says how the engine liked the site, if this is about it: whether it is on its disk, or what
    /// is wrong.
    fn take(
        &mut self,
        message: Result<Event, Unreadable>,
        asked: &Option<Asked>,
        asked_status: Instant,
    ) -> Option<Result<bool, Vec<Broken>>> {
        let is_asked =
            |revision| (asked.as_ref()).is_some_and(|asked| asked.id.revision == revision);
        match message {
            Ok(Event::Applied { revision, saved }) if is_asked(revision) => {
                return Some(Ok(saved));
            }
            Ok(Event::Rejected { revision, why }) if is_asked(revision) => return Some(Err(why)),
            Ok(Event::Ring { call, extension }) => {
                self.wake(WakeEvent::Started { call, extension });
            }
            Ok(Event::RingOver { call, answered }) => {
                self.wake(WakeEvent::Ended { call, answered });
            }
            Ok(Event::Status(status)) => {
                self.progress
                    .send_modify(|progress| progress.status = Some((status, asked_status)));
            }
            Ok(_) | Err(Unreadable::Entry { .. }) => {}
            Err(Unreadable::Site { why, .. } | Unreadable::Other { why }) => {
                let problem = format!("a message of the call engine makes no sense: {why}");
                self.complaints.add(&problem);
            }
        }
        None
    }

    fn wake(&mut self, event: WakeEvent) {
        if let Err(mpsc::error::TrySendError::Full(_)) = self.wakes.try_send(event) {
            self.complaints
                .add("phones were not woken: too many calls at once");
        }
    }

    fn applied(&mut self, target: u64, id: SiteId, is_saved: bool) {
        self.in_use = Some(id);
        self.relapses.takes(id.revision);
        self.untold = None;
        self.settles = Some(Instant::now() + self.timing.settled_after);
        self.backoff.reset();
        self.progress.send_modify(|progress| {
            progress.tried = target;
            progress.applied = target;
            progress.revision = Some(id.revision);
            progress.reason = None;
            progress.set_aside = None;
            // Anything still waiting came in since this was sent.
            progress.since = SystemTime::now();
        });
        self.is_saved(is_saved);
        // What it has said before was about the site before this one.
        self.look.notify_one();
    }

    /// Whether this is the site with all changes.
    fn has_everything(&self, revision: u64) -> bool {
        let progress = self.progress.borrow();
        progress.applied == progress.wanted
            && self.in_use.is_some_and(|site| site.revision == revision)
    }

    /// Whether the site with all changes is on the disk of the engine, which goes on trying by
    /// itself if it is not.
    fn is_saved(&mut self, is_saved: bool) {
        self.progress.send_if_modified(|progress| {
            let is_new = progress.unsaved_since.is_none() != is_saved;
            if is_new {
                progress.unsaved_since = (!is_saved).then(SystemTime::now);
            }
            is_new
        });
        if !is_saved {
            self.warn("the call engine uses the changes, but cannot save them to its disk");
        } else if self.last_warning.take().is_some() {
            info!("the call engine has all changes again");
        }
    }

    /// Says when to try again. An older engine can know a stricter rule. It gets the site once more
    /// without the rows that it names, because the change can be that a phone was removed.
    fn refused(&mut self, target: u64, why: Vec<Broken>) -> Option<Instant> {
        self.relapses.refuses();
        let is_first = self.refused.is_empty();
        let is_about_all = why.iter().all(|broken| &*broken.row == "site");
        let first = why.first().cloned().unwrap_or(Broken {
            row: "site".into(),
            rule: "It does not say why.".into(),
        });
        if is_first && !is_about_all {
            self.refused = why;
            return Some(Instant::now());
        }
        let again = self.failed(target, &Trouble::Refused(self.names.name(first)));
        // It may only have had no time. To a row it would say no again.
        is_about_all.then_some(again)
    }

    /// Writes down that the changes up to this one are still waiting. Says when to try again.
    fn failed(&mut self, target: u64, trouble: &Trouble) -> Instant {
        let mut is_waiting = false;
        let link_trouble = trouble.kind().map(|kind| LinkTrouble {
            kind,
            reason: trouble.reason(),
        });
        self.progress.send_modify(|progress| {
            // Whether the database can be read says nothing about the engine.
            if !matches!(trouble, Trouble::Db(_)) {
                progress.link_trouble = link_trouble;
            }
            is_waiting = progress.applied < progress.wanted;
            if is_waiting {
                progress.tried = progress.tried.max(target);
                progress.reason = Some(trouble.reason());
            }
        });
        if is_waiting {
            let text = "changes are saved but not applied yet: a removed phone may still ring";
            self.warn(&format!("{text}. The call engine: {trouble}"));
        } else {
            self.warn(&format!(
                "the connection to the call engine is gone: {trouble}"
            ));
        }
        self.backoff.next_try(self.tried_at)
    }

    fn warn(&mut self, text: &str) {
        let is_due = |last: Instant| last.elapsed() >= self.timing.remind_every;
        if self.last_warning.is_none_or(is_due) {
            warn!("{text}");
            self.last_warning = Some(Instant::now());
        } else {
            debug!("{text}");
        }
    }
}

async fn until(time: Option<Instant>) {
    match time {
        Some(time) => sleep_until(time).await,
        None => std::future::pending().await,
    }
}

/// Messages to and from the engine.
struct Wire {
    read: OwnedReadHalf,
    reader: Reader<Event>,
    /// The next message, if it was looked for already.
    waiting: Option<Result<Event, Unreadable>>,
    input: Box<[u8]>,
    output: Output,
}

/// What this server has said, and the engine has not read yet.
struct Output {
    to: OwnedWriteHalf,
    bytes: Vec<u8>,
    written: usize,
}

impl Output {
    /// Nothing is lost when this is dropped before it is done.
    async fn write_some(&mut self) -> Result<(), Trouble> {
        match self.to.write(&self.bytes[self.written..]).await {
            Ok(0) | Err(_) => Err(Trouble::Gone),
            Ok(count) => {
                self.written += count;
                if self.written == self.bytes.len() {
                    self.bytes.clear();
                    self.written = 0;
                }
                Ok(())
            }
        }
    }
}

impl Wire {
    fn new(stream: UnixStream) -> Self {
        let (read, write) = stream.into_split();
        Self {
            read,
            reader: Reader::new(),
            waiting: None,
            input: vec![0; READ_AT_ONCE].into(),
            output: Output {
                to: write,
                bytes: Vec::new(),
                written: 0,
            },
        }
    }

    /// It is written while `next` waits.
    fn send(&mut self, order: &Order) -> Result<(), FrameError> {
        self.output.bytes.extend(link::write(order)?);
        Ok(())
    }

    fn is_writing(&self) -> bool {
        !self.output.bytes.is_empty()
    }

    /// Call this now and then. What is being written shows as well that this server is there.
    fn stay_alive(&mut self) -> Result<(), FrameError> {
        if self.is_writing() {
            return Ok(());
        }
        self.send(&Order::Alive)
    }

    /// Every message comes through here.
    fn read_next(&mut self) -> Result<Option<Result<Event, Unreadable>>, FrameError> {
        Ok(self.reader.next()?.map(heard::limited))
    }

    /// Whether `next` has one at once.
    fn has_message(&mut self) -> Result<bool, FrameError> {
        if self.waiting.is_none() {
            self.waiting = self.read_next()?;
        }
        Ok(self.waiting.is_some())
    }

    async fn greeting(&mut self) -> Result<Greeting, Trouble> {
        match self.next().await? {
            Ok(Event::Hello { protocol, .. }) if protocol != PROTOCOL => {
                Err(Trouble::OtherVersion(protocol))
            }
            Ok(Event::Hello {
                formats,
                database,
                revision,
                set_aside,
                journal,
                uses_lines,
                ..
            }) => Ok(Greeting {
                formats,
                database,
                revision,
                set_aside,
                journal,
                uses_lines,
            }),
            _ => Err(Trouble::Nonsense("it did not begin with Hello".into())),
        }
    }

    /// The next message. Nothing is lost when this is dropped before it is done.
    async fn next(&mut self) -> Result<Result<Event, Unreadable>, Trouble> {
        if let Some(message) = self.waiting.take() {
            return Ok(message);
        }
        loop {
            if let Some(message) = self.read_next()? {
                return Ok(message);
            }
            tokio::select! {
                read = self.read.read(&mut self.input) => match read {
                    Ok(0) | Err(_) => return Err(Trouble::Gone),
                    Ok(count) => self.reader.add(&self.input[..count]),
                },
                written = self.output.write_some(), if !self.output.bytes.is_empty() => written?,
            }
        }
    }
}

#[cfg(test)]
mod tests;
