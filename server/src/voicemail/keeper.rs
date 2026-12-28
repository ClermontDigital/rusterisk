//! Keeps the database in line with the messages on the disk, and has the engine do what someone
//! wants done with them.
//!
//! It looks at everything now and then, so it does not matter if it misses something. Nothing
//! depends on it: when it cannot go on, the engine still takes messages.

use std::{
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant, SystemTime},
};

use thiserror::Error;
use tokio::{sync::Notify, task::JoinSet, time::sleep};
use tracing::{error, info, warn};

use super::{Recording, Scan, Store, StoreError, VoicemailRules};
use crate::{
    complaints::Complaints,
    db::{Db, DbError, MessagePlace, Task},
};

#[derive(Debug, Clone)]
pub struct VoicemailTiming {
    pub look_every: Duration,
    /// The same while the engine has not done everything that it should.
    pub try_again: Duration,
    /// The shortest time from one look to the next. Many callers at once cause many hints.
    pub pause: Duration,
}

impl Default for VoicemailTiming {
    fn default() -> Self {
        Self {
            look_every: Duration::from_secs(60 * 60),
            try_again: Duration::from_secs(60),
            pause: Duration::from_secs(1),
        }
    }
}

/// How many things to have done before looking at the files again.
const TASKS_AT_ONCE: usize = 50;

/// What the engine has failed at in so many looks, one after the other, it will not do a minute
/// later either. From then on it is asked as seldom as when nothing is to be done, and at once
/// when somebody wants something new.
const GIVES_UP_AFTER: u32 = 5;

/// How often to look again at once after something was done. If there is still something then, it
/// can wait.
const LOOKS_AT_ONCE: usize = 5;

/// When every mailbox has the same trouble, a few of them say enough.
const PROBLEMS_LOGGED: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoicemailState {
    /// The engine takes no messages: it is from before it could, or cannot use its folder. Only the
    /// engine knows that, and not what is said here about the files.
    Off,
    Ready,
    /// No messages are taken.
    Full,
    Unreadable,
}

impl VoicemailState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Ready => "ready",
            Self::Full => "full",
            Self::Unreadable => "unreadable",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Health {
    pub state: VoicemailState,
    /// What all messages together take, as far as it is known.
    pub bytes: u64,
}

/// The messages, for everyone who wants to know about them or have them changed.
pub struct Voicemail {
    store: Store,
    rules: VoicemailRules,
    health: Mutex<Health>,
    look: Notify,
}

impl Voicemail {
    pub fn new(rules: VoicemailRules) -> Self {
        // Until the first look, nothing is known.
        let state = VoicemailState::Unreadable;
        Self {
            store: Store::new(rules.dir.clone()),
            rules,
            health: Mutex::new(Health { state, bytes: 0 }),
            look: Notify::new(),
        }
    }

    pub fn rules(&self) -> &VoicemailRules {
        &self.rules
    }

    pub fn health(&self) -> Health {
        *self.health.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set_health(&self, health: Health) {
        *self.health.lock().unwrap_or_else(PoisonError::into_inner) = health;
    }

    /// Call this when the database says that something is wanted. Nobody has to wait for it.
    pub fn look_soon(&self) {
        self.look.notify_one();
    }

    /// Comes back once somebody has asked for a look.
    #[cfg(test)]
    pub async fn is_told(&self) {
        self.look.notified().await;
    }

    pub async fn open(&self, place: &MessagePlace) -> Result<Recording, StoreError> {
        self.store.open(place.extension, place.message).await
    }
}

/// Runs a part that nothing else depends on, and starts it again if it ends.
pub async fn keep_running<F>(part: &'static str, pause: Duration, start: impl Fn() -> F)
where
    F: Future<Output = ()> + Send + 'static,
{
    loop {
        // A set stops what is in it when it is dropped, a handle would not.
        let mut running = JoinSet::new();
        running.spawn(start());
        let ended = running.join_next().await;
        // A panic has already been printed, with its place in the code.
        let panicked = matches!(ended, Some(Err(error)) if error.is_panic());
        error!(
            part,
            panicked, "this part ended unexpectedly. It starts again, and stops no call"
        );
        sleep(pause).await;
    }
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NotDone {
    #[error("the call engine cannot be reached")]
    Unreachable,
    #[error("the call engine cannot do that")]
    Impossible,
    /// Not with what the engine goes by now. The next thing may well be done.
    #[error("the call engine does not have the newest settings")]
    Waits,
    #[error("the call engine has failed: {0}")]
    Failed(Box<str>),
}

/// Whoever may change the files, which is only the engine.
pub trait CarryOut: Send + Sync {
    /// Comes back when it is done, and the change is on the disk. The same again does no harm.
    fn carry_out(&self, task: Task) -> BoxFuture<'_, Result<(), NotDone>>;
}

pub struct Keeper {
    pub voicemail: Arc<Voicemail>,
    pub db: Db,
    pub engine: Arc<dyn CarryOut>,
    /// There are messages to be mailed.
    pub mail: Arc<Notify>,
    pub timing: VoicemailTiming,
}

/// What a keeper knows from one look to the next.
#[derive(Default)]
struct Memory {
    /// When the database last followed the files.
    followed: Option<Instant>,
    /// What the log has been told already.
    problems: Vec<String>,
    complaints: Complaints,
    /// In how many looks, one after the other, the engine has failed and got nothing done.
    failed: u32,
}

/// When to look again.
#[derive(Debug, PartialEq, Eq)]
enum Again {
    /// Something has changed.
    Soon,
    /// Something is still to be done.
    Later,
    Sometime,
}

impl Keeper {
    /// Runs until it is stopped from outside.
    pub async fn run(self) {
        let mut memory = Memory::default();
        let mut looks = 0;
        loop {
            let again = self.look(&mut memory).await.unwrap_or_else(|error| {
                let problem = format!("the messages could not be followed: {error}");
                memory.complaints.add(&problem);
                Again::Later
            });
            sleep(self.timing.pause).await;
            looks += 1;
            let wait = match again {
                Again::Soon if looks < LOOKS_AT_ONCE => continue,
                Again::Soon | Again::Later => self.timing.try_again,
                Again::Sometime => self.timing.look_every,
            };
            tokio::select! {
                () = self.voicemail.look.notified() => {}
                () = sleep(wait) => {}
            }
            looks = 0;
        }
    }

    /// Looks at everything once.
    async fn look(&self, memory: &mut Memory) -> Result<Again, DbError> {
        let expects_messages = self.db.has_voicemail().await?;
        let scan = self.voicemail.store.scan(expects_messages).await;
        self.judge(scan.as_ref(), memory);
        let mut again = Again::Later;
        if let Ok(scan) = &scan {
            let now = Instant::now();
            let elapsed = memory.followed.map(|then| now.duration_since(then));
            let keep_for = self.voicemail.rules.keep_for;
            let followed = self
                .db
                .follow_files(&scan.found, keep_for, SystemTime::now(), elapsed)
                .await?;
            memory.followed = Some(now);
            if followed.is_mail_due {
                self.mail.notify_one();
            }
            if followed.doubles > 0 {
                let problem = "there are messages that are in more than one mailbox";
                memory.complaints.add(problem);
            }
            if followed.unasked > 0 {
                let problem = "messages have changed or are gone, and nobody has asked for that";
                memory.complaints.add(problem);
            }
            if followed.unknown > 0 {
                let problem = "there are messages on the disk that belong to no extension here. \
                               Nobody can hear them, and they are erased when messages of their \
                               age are";
                memory.complaints.add(problem);
            }
            again = Again::Sometime;
        }
        // Also when the files cannot be read here. The engine may well reach them.
        Ok(self.carry_out(memory).await?.unwrap_or(again))
    }

    /// For the status and the log.
    fn judge(&self, scan: Result<&Scan, &StoreError>, memory: &mut Memory) {
        let rules = &self.voicemail.rules;
        let (health, problems) = match scan {
            Ok(scan) => {
                let state = if scan.is_unreadable {
                    VoicemailState::Unreadable
                } else if scan.bytes >= rules.space || scan.free < rules.free_to_record {
                    VoicemailState::Full
                } else {
                    VoicemailState::Ready
                };
                let bytes = scan.bytes;
                (Health { state, bytes }, scan.problems.clone())
            }
            Err(error) => {
                let state = VoicemailState::Unreadable;
                let bytes = self.voicemail.health().bytes;
                (Health { state, bytes }, vec![error.to_string()])
            }
        };
        let before = self.voicemail.health();
        self.voicemail.set_health(health);
        // Only what is new, because this happens again and again.
        let new = problems.iter().filter(|p| !memory.problems.contains(p));
        for problem in new.take(PROBLEMS_LOGGED) {
            warn!(problem, "there is trouble with the messages on the disk");
        }
        memory.problems = problems;
        match (before.state, health.state) {
            (before, now) if before == now => {}
            (_, VoicemailState::Full) => warn!(
                bytes = health.bytes,
                "voicemail is full: no messages are taken until there is space again"
            ),
            (_, VoicemailState::Unreadable) => {
                warn!("messages cannot be shown or mailed. The call engine still takes them");
            }
            (_, VoicemailState::Ready) => info!("voicemail is ready"),
            (_, VoicemailState::Off) => {}
        }
    }

    /// Has the engine do what is still to be done. `None` if there is nothing.
    async fn carry_out(&self, memory: &mut Memory) -> Result<Option<Again>, DbError> {
        let tasks = self.db.tasks().await?;
        if tasks.is_empty() {
            // What could not be done can go away by itself as well.
            memory.failed = 0;
            return Ok(None);
        }
        let (mut done, mut has_failed) = (0, false);
        for task in tasks {
            match self.engine.carry_out(task).await {
                Ok(()) => {
                    done += 1;
                    // Whether a message is gone or heard, the files say.
                    if let Task::Erase(extension) = task {
                        self.db.mailbox_erased(extension).await?;
                    }
                    if done == TASKS_AT_ONCE {
                        break;
                    }
                }
                Err(error @ NotDone::Failed(_)) => {
                    has_failed = true;
                    let problem = format!("messages were not changed or deleted: {error}");
                    memory.complaints.add(&problem);
                }
                Err(NotDone::Waits) => {}
                // The others would only fail in the same way.
                Err(NotDone::Unreachable | NotDone::Impossible) => break,
            }
        }
        if done > 0 {
            memory.failed = 0;
            return Ok(Some(Again::Soon));
        }
        if has_failed {
            memory.failed = memory.failed.saturating_add(1);
        }
        // Only a look that has failed itself. One that found the engine away has nothing to do
        // with what cannot be done, and comes again as soon as any other.
        let again = match has_failed && memory.failed >= GIVES_UP_AFTER {
            true => Again::Sometime,
            false => Again::Later,
        };
        Ok(Some(again))
    }
}

#[cfg(test)]
mod tests;
