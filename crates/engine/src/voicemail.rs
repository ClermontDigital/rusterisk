//! The thread that takes messages down.
//!
//! It waits for a disk, and nobody waits for it. If the disk hangs, whoever would leave a message
//! hears nothing for a moment and is refused, and every other call goes on. So the watchdog does not
//! look at this thread, and its folder is not the one that the engine needs to begin.

use std::{
    collections::VecDeque,
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

use ::sound::Recorded;
use calls::Input;
use tokio::{sync::oneshot, time};
use tracing::{error, info, warn};
use types::{ExtensionId, LegId, MessageEvent, MessageOrder, Random};

use self::mailboxes::{Left, Mailboxes, Speaker, Why};
use crate::{
    complaints::Complaints,
    files::{Files, Folder},
    memory::{Level, Memory},
    queue::Sender,
    world::{Clock, SystemRandom},
};

pub use self::mailboxes::Change;

mod mailboxes;

/// While somebody speaks, what was said is written down this often.
const WRITE_EVERY: Duration = Duration::from_secs(1);
/// So many packets can wait for the disk, which are 8 seconds of 20 messages at once. Of what comes
/// then, nothing is kept, and the message has silence there.
const PACKETS: usize = 8192;
/// So many changes can wait. The server sends them again.
const CHANGES: usize = 64;
/// How long the server's thread waits for one.
const PATIENCE: Duration = Duration::from_secs(2);
/// After a panic. Something is wrong with this program then, and it must not go round in circles.
const REST: Duration = Duration::from_secs(1);
/// While there is no folder that it can use, it looks for one this often: a volume can come late,
/// and its rights can be put right while the engine runs.
const LOOKS_AGAIN: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 60_000 });

type Say = oneshot::Sender<Result<(), Box<str>>>;

/// What this thread is asked for, in the order in which it is done.
enum Job {
    Order(MessageOrder),
    Sound(Recorded),
    Change(Change, Say),
}

impl Job {
    fn begins(&self, leg: LegId) -> bool {
        matches!(self, Self::Order(MessageOrder::Begin { leg: it, .. }) if *it == leg)
    }
}

#[derive(Default)]
struct State {
    jobs: VecDeque<Job>,
    packets: usize,
    changes: usize,
    /// There was no room for so many packets.
    lost: u64,
    takes_messages: bool,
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

/// What the other threads have of it.
#[derive(Clone)]
pub struct Voicemail {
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

impl Voicemail {
    /// For the exchange. It never waits, and nothing gets lost: a call has one message at most, and
    /// if it ends before its turn has come, both words about it are gone.
    pub fn order(&self, order: MessageOrder) {
        let mut state = self.shared.state();
        if let MessageOrder::End { leg } = order
            && let Some(place) = state.jobs.iter().position(|job| job.begins(leg))
        {
            state.jobs.remove(place);
            return;
        }
        state.jobs.push_back(Job::Order(order));
        self.shared.changed.notify_all();
    }

    /// For the thread that passes sound on. The other one does not wake up for each packet, because
    /// it looks once in a while as long as anybody speaks.
    pub fn sound(&self, packets: impl Iterator<Item = Recorded>) {
        let mut packets = packets.peekable();
        if packets.peek().is_none() {
            return;
        }
        let mut state = self.shared.state();
        for packet in packets {
            if state.packets < PACKETS {
                state.packets += 1;
                state.jobs.push_back(Job::Sound(packet));
            } else {
                state.lost += 1;
            }
        }
    }

    /// For the server. Goes well only when it is on the disk, and one that does not go well is
    /// not done later either.
    pub async fn change(&self, change: Change) -> Result<(), Box<str>> {
        let (say, answer) = oneshot::channel();
        {
            let mut state = self.shared.state();
            if state.changes >= CHANGES {
                return Err(TOO_MANY.into());
            }
            state.changes += 1;
            state.jobs.push_back(Job::Change(change, say));
            self.shared.changed.notify_all();
        }
        let answer = time::timeout(PATIENCE, answer).await;
        answer.map_or_else(
            |_| Err(TOO_SLOW.into()),
            |it| it.unwrap_or(Err(TOO_SLOW.into())),
        )
    }

    /// Whether there is a folder that it can use.
    pub fn takes_messages(&self) -> bool {
        self.shared.state().takes_messages
    }
}

const TOO_MANY: &str = "there is too much to do at once";
const TOO_SLOW: &str = "the disk for voicemail does not answer";
const NO_FOLDER: &str = "the folder for voicemail cannot be used";

/// How much memory it holds at most: the sound that waits for the thread, and for each leg that
/// there can be a second of sound that waits for the disk, in both forms that it has on its way.
#[cfg(test)]
pub fn most_bytes() -> usize {
    use types::limits::LEGS;

    let (packet, second) = (160, 8000);
    let waiting = PACKETS * (packet + size_of::<Job>() + 2 * size_of::<usize>());
    waiting + LEGS * 2 * second
}

/// The other end of it, before it runs.
pub struct Opening(Arc<Shared>);

pub fn begin() -> (Voicemail, Opening) {
    let shared = Arc::new(Shared::default());
    let voicemail = Voicemail {
        shared: Arc::clone(&shared),
        _open: Arc::new(Open(Arc::clone(&shared))),
    };
    (voicemail, Opening(shared))
}

impl Opening {
    /// The whole life of the thread.
    pub fn run(self, folder: &Path, most: u64, world: (Clock, Memory), to_exchange: Sender<Input>) {
        let open = || Folder::open_for_group(folder);
        let random = || SystemRandom::new().map(|it| Box::new(it) as Box<dyn Random + Send>);
        self.run_with(open, random, most, world, to_exchange);
    }

    fn run_with<F: Files>(
        self,
        open: impl Fn() -> F,
        random: impl Fn() -> io::Result<Box<dyn Random + Send>>,
        most: u64,
        (clock, memory): (Clock, Memory),
        to_exchange: Sender<Input>,
    ) {
        let thread = VoicemailThread {
            open: || Mailboxes::open(open(), most, random()?, clock.now()),
            mailboxes: None,
            written: Instant::now(),
            looked: Instant::now(),
            refused: Complaints::default(),
            clock,
            memory,
            to_exchange,
            shared: self.0,
        };
        thread.run();
    }
}

struct VoicemailThread<F, O> {
    open: O,
    /// `None`: nobody can leave a message.
    mailboxes: Option<Mailboxes<F>>,
    /// When what was said was last written down.
    written: Instant,
    /// When it last looked for the folder.
    looked: Instant,
    refused: Complaints,
    clock: Clock,
    /// How much of it the engine uses, as the main thread finds it.
    memory: Memory,
    to_exchange: Sender<Input>,
    shared: Arc<Shared>,
}

impl<F: Files, O: Fn() -> io::Result<Mailboxes<F>>> VoicemailThread<F, O> {
    /// Ends when nobody can want anything any more. What was said until then is kept.
    fn run(mut self) {
        self.look(true);
        while let Some(jobs) = self.next() {
            if self.mailboxes.is_none() && self.looked.elapsed() >= LOOKS_AGAIN {
                self.look(false);
            }
            for job in jobs {
                self.safely(|it| it.work(job));
            }
            if self.written.elapsed() >= WRITE_EVERY {
                self.safely(Self::write);
                self.written = Instant::now();
            }
        }
        self.safely(|it| {
            for leg in it.speakers() {
                it.end(leg);
            }
        });
    }

    /// After a panic, nobody knows what is in memory. The disk does.
    fn safely(&mut self, work: impl FnOnce(&mut Self)) {
        let speakers = self.speakers();
        // What it said is in the log already.
        if catch_unwind(AssertUnwindSafe(|| work(self))).is_err() {
            thread::sleep(REST);
            speakers.into_iter().for_each(|leg| self.no(leg));
            self.look(true);
        }
    }

    /// Looks for the folder and counts what is in it. `says`: whether the log hears that there is
    /// none, which it has heard already when this only looks once more.
    fn look(&mut self, says: bool) {
        self.mailboxes = None;
        self.looked = Instant::now();
        let mailboxes = catch_unwind(AssertUnwindSafe(|| (self.open)()));
        match mailboxes {
            Ok(Ok(mailboxes)) => {
                info!("taking messages");
                self.mailboxes = Some(mailboxes);
            }
            Ok(Err(error)) if says => {
                error!(%error, "{NO_FOLDER}, so nobody can leave a message");
            }
            // In the log already.
            Ok(Err(_)) | Err(_) => {}
        }
        self.shared.state().takes_messages = self.mailboxes.is_some();
    }

    /// Waits until there is something to do. `None`: it is over.
    fn next(&self) -> Option<VecDeque<Job>> {
        let is_idle = |state: &mut State| state.jobs.is_empty() && !state.is_over;
        let (state, changed) = (self.shared.state(), &self.shared.changed);
        // With somebody who speaks it wakes up to write, and without a folder to look for one.
        let most = match &self.mailboxes {
            Some(mailboxes) if mailboxes.is_idle() => None,
            Some(_) => Some(WRITE_EVERY.saturating_sub(self.written.elapsed())),
            None => Some(LOOKS_AGAIN.saturating_sub(self.looked.elapsed())),
        };
        let mut state = match most {
            None => {
                let waited = changed.wait_while(state, is_idle);
                waited.unwrap_or_else(PoisonError::into_inner)
            }
            Some(most) => {
                let waited = changed.wait_timeout_while(state, most, is_idle);
                waited.unwrap_or_else(PoisonError::into_inner).0
            }
        };
        if state.jobs.is_empty() && state.is_over {
            return None;
        }
        (state.packets, state.changes) = (0, 0);
        let lost = std::mem::take(&mut state.lost);
        let jobs = std::mem::take(&mut state.jobs);
        drop(state);
        if lost > 0 {
            warn!(
                lost,
                "the disk for voicemail was too slow, and messages have gaps"
            );
        }
        Some(jobs)
    }

    fn speakers(&self) -> Vec<LegId> {
        self.mailboxes
            .as_ref()
            .map(Mailboxes::speakers)
            .unwrap_or_default()
    }

    fn work(&mut self, job: Job) {
        // What somebody says is held in memory until it is written, and that is in nobody's
        // budget. So from here on no recording begins, and those that run go on.
        if let Job::Order(MessageOrder::Begin { leg, extension, .. }) = &job
            && self.memory.level() >= Level::Tight
        {
            if let Some(unsaid) = self.refused.add(self.clock.now().since_start) {
                let why = "the engine uses more memory than it should";
                warn!(unsaid, %extension, why, "nobody can leave a message there now");
            }
            self.no(*leg);
            return;
        }
        let Some(mailboxes) = &mut self.mailboxes else {
            match job {
                Job::Order(MessageOrder::Begin { leg, .. }) => self.no(leg),
                Job::Order(MessageOrder::End { .. }) | Job::Sound(_) => {}
                Job::Change(_, say) => {
                    let _ = say.send(Err(NO_FOLDER.into()));
                }
            }
            return;
        };
        match job {
            Job::Order(MessageOrder::Begin {
                leg,
                record,
                extension,
                number,
                device,
            }) => {
                let speaker = Speaker {
                    leg,
                    record,
                    extension,
                    number,
                    device,
                };
                match mailboxes.begin(self.clock.now(), speaker) {
                    Ok(()) => self.say(MessageEvent::Go { leg }),
                    Err(why) => {
                        self.refuse(extension, &why);
                        self.no(leg);
                    }
                }
            }
            Job::Order(MessageOrder::End { leg }) => self.end(leg),
            Job::Sound(Recorded { leg, at, sound }) => mailboxes.says(leg, at, &sound),
            Job::Change(change, say) => {
                // Whoever asked has heard that it failed, and asks again. Done this late, it
                // could take away what has come since.
                if say.is_closed() {
                    warn!("a change to voicemail waited too long for the disk, and is left undone");
                    return;
                }
                let (done, speakers) = mailboxes.change(change);
                speakers.into_iter().for_each(|leg| self.no(leg));
                // If nobody waits any more, the server asks again.
                let _ = say.send(done.map_err(|error| error.to_string().into()));
            }
        }
    }

    fn refuse(&mut self, extension: ExtensionId, why: &Why) {
        let why = match why {
            Why::Rule(why) => why.as_str().to_owned(),
            Why::Disk(error) => error.to_string(),
        };
        if let Some(unsaid) = self.refused.add(self.clock.now().since_start) {
            warn!(unsaid, %extension, why, "nobody can leave a message there now");
        }
    }

    fn write(&mut self) {
        let stuck = self.mailboxes.as_mut().map(Mailboxes::write);
        stuck.into_iter().flatten().for_each(|leg| self.no(leg));
    }

    fn end(&mut self, leg: LegId) {
        let now = self.clock.now();
        let left = self.mailboxes.as_mut().and_then(|it| it.end(now, leg));
        if let Some(left) = left {
            let Left {
                record,
                extension,
                message,
                seconds,
            } = left;
            info!(%record, %extension, %message, seconds, "somebody has left a message");
            self.say(MessageEvent::Left {
                record,
                extension,
                message,
                seconds,
            });
        }
    }

    fn no(&self, leg: LegId) {
        self.say(MessageEvent::No { leg });
    }

    fn say(&self, event: MessageEvent) {
        // If the exchange has no room, the call ends by itself after a moment, and the server finds
        // the message when it looks.
        if self.to_exchange.send(Input::Message(event)).is_err() {
            warn!("the exchange has no time to hear of a message");
        }
    }
}

#[cfg(test)]
mod tests;
