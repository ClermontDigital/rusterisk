//! Mail about new messages, and a few others.
//!
//! Nothing waits for it. A mail server that is slow, wrong or gone costs mails, and never a
//! message or a call. Addresses, keys and what the mail server says are never logged.

#[cfg(test)]
pub(crate) mod fake;
mod letter;
mod limit;
mod sender;
pub mod settings;
#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use jiff::tz::TimeZone;
use thiserror::Error;
use tokio::{
    sync::Notify,
    task::{self, JoinError, JoinSet},
    time::sleep,
};
use tracing::{info, warn};

use self::{
    letter::Writer,
    limit::Hourly,
    sender::{MailError, Sender},
};
pub use self::{
    letter::{Caretaker, Letter, Person, heard_elsewhere, moved},
    settings::{
        Encryption, MAIL_FROM, MailServer, MailSettings, SMTP_CA_FILE, SMTP_PASSWORD_FILE,
        SMTP_SERVER, SMTP_TLS, SMTP_USER, WARNING_MAIL,
    },
};
/// Mail is in the same three states as pushes.
pub use crate::push::PushState as MailState;
use crate::{
    backoff::Backoff,
    complaints::Complaints,
    db::{Claim, Db, DbError, DueMail, DueNotice, NewLink, Patience},
    signin::site::SiteUrl,
    types::{ExtensionId, ExtensionNumber, LinkKey, MailAddress, MessageId, SecretHash},
    voicemail::Voicemail,
};

/// How many mails about messages may go out in an hour.
const PER_EXTENSION: usize = 10;
const PER_SITE: usize = 100;
/// The same for what someone asks for. It does not take anything from the others.
const ASKED_PER_EXTENSION: usize = 10;
const ASKED_PER_SITE: usize = 50;

/// How long a link works.
const LINK_LIFE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Many mail servers refuse more than this.
const LARGEST_RECORDING: u64 = 10_000_000;
/// To go into a mail, a recording is read in one piece.
const LONGEST_WAIT: u32 = 60;
/// With waits of 1, 2, 4, 8, 16, 32 and then always 60 minutes, this takes a day and 3 minutes.
const TRIES: u32 = 30;
/// A mail that got no answer may have arrived. After so many of them, it has probably arrived often
/// enough, or never will.
const TIMEOUTS: u32 = 3;
/// How long to wait after no answer, as a multiple of the first wait.
const AFTER_TIMEOUT: u32 = 15;

/// So that one that gets no answer does not keep the others waiting.
const AT_ONCE: usize = 4;
/// After so many mails in a row that had nothing to send any more, the line rests like after a
/// fault of the database.
const GONE_IN_A_ROW: u32 = 8;

#[derive(Debug, Clone)]
pub struct MailTiming {
    /// How often to look for mails that have to be tried again.
    pub look_every: Duration,
    /// Until the mail server is ready for a mail.
    pub connect: Duration,
    /// For one mail. Some servers look into it for minutes before they answer.
    pub send: Duration,
    /// The same when someone waits for it. Must be shorter than the time a request may take.
    pub send_now: Duration,
    /// Before the second try. Every further one waits for twice as long, up to 60 times this.
    pub try_again: Duration,
}

impl Default for MailTiming {
    fn default() -> Self {
        Self {
            look_every: Duration::from_secs(60),
            connect: Duration::from_secs(20),
            send: Duration::from_secs(5 * 60),
            send_now: Duration::from_secs(20),
            try_again: Duration::from_secs(60),
        }
    }
}

/// Why a mail that someone asked for did not go out.
#[derive(Debug, Error)]
pub enum MailTrouble {
    #[error("{0}")]
    Db(#[from] DbError),
    #[error("there is no address to send it to")]
    NoAddress,
    #[error("no mail server is set up")]
    NotConfigured,
    #[error("the mail server did not take it")]
    Failed,
    #[error("there were too many")]
    TooMany(Duration),
}

enum Provider {
    NotConfigured,
    /// The settings are wrong, which only a new start changes.
    Unusable,
    Configured(Box<Sender>),
}

/// What goes out next.
enum Job {
    Notice(DueNotice),
    One(Box<DueMail>),
    /// More than may go out one by one. They are all for the same extension.
    Many(Vec<DueMail>),
}

/// What a mail is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    Notice(i64),
    Message(MessageId),
}

impl Job {
    fn keys(&self) -> Vec<Key> {
        let of = |mail: &DueMail| Key::Message(mail.message.id);
        match self {
            Self::Notice(notice) => vec![Key::Notice(notice.id)],
            Self::One(mail) => vec![of(mail)],
            Self::Many(mails) => mails.iter().map(of).collect(),
        }
    }
}

/// What came of a mail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// Sent or not, the mail server takes mails.
    Done,
    /// No other mail would get through either.
    General,
    /// It was not even tried, because of the database, or because there is no mail server.
    NotTried,
    /// There was nothing to send any more: somebody has heard or deleted the message meanwhile,
    /// or another one was quicker with this mail. That says nothing about the others.
    Gone,
}

/// Who gets mail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Receivers {
    Everyone,
    /// Whoever looks after the site, if anybody. The other addresses are in the data, and that is
    /// not right yet.
    Caretaker(Option<MailAddress>),
}

impl Receivers {
    fn has(&self, address: &MailAddress) -> bool {
        match self {
            Self::Everyone => true,
            Self::Caretaker(caretaker) => caretaker.as_ref() == Some(address),
        }
    }
}

/// The mails that are going out now.
struct Line {
    receivers: Receivers,
    sending: JoinSet<Outcome>,
    busy: HashMap<task::Id, Vec<Key>>,
    backoff: Backoff,
    /// Since the last mail showed that none gets through, only one is tried, and not before this.
    paused: Option<Instant>,
    /// How many in a row had nothing to send any more.
    gone: u32,
}

impl Line {
    fn has_room(&self) -> bool {
        match self.paused {
            Some(until) => until <= Instant::now() && self.sending.is_empty(),
            None => self.sending.len() < AT_ONCE,
        }
    }

    fn is_busy(&self, key: Key) -> bool {
        self.busy.values().flatten().any(|busy| *busy == key)
    }

    fn end(&mut self, ended: Result<(task::Id, Outcome), JoinError>, look_every: Duration) {
        let (id, outcome) = match ended {
            Ok(ended) => ended,
            // It has panicked, which must not happen again at once.
            Err(error) => (error.id(), Outcome::NotTried),
        };
        self.busy.remove(&id);
        let now = Instant::now();
        match outcome {
            Outcome::Done => {
                self.backoff.reset();
                self.paused = None;
                self.gone = 0;
            }
            Outcome::General if self.paused.is_some_and(|until| until > now) => {}
            Outcome::General => self.paused = Some(now + self.backoff.next_wait()),
            Outcome::NotTried => self.paused = Some(now + look_every),
            // Once, somebody was quicker. Again and again, the database gives out what it does
            // not let go, and that must not go round in circles.
            Outcome::Gone => {
                self.gone += 1;
                if self.gone >= GONE_IN_A_ROW {
                    self.gone = 0;
                    self.paused = Some(now + look_every);
                }
            }
        }
    }
}

pub struct Mailer {
    provider: Provider,
    /// Whether the last mail failed.
    failing: AtomicBool,
    writer: Writer,
    db: Db,
    voicemail: Arc<Voicemail>,
    /// Somebody has a mail to send.
    due: Arc<Notify>,
    timing: MailTiming,
    messages: Hourly,
    asked: Hourly,
    /// One at a time, so that nobody gets a link that another one has already replaced.
    renewing: tokio::sync::Mutex<()>,
    complaints: Mutex<Complaints>,
}

impl Mailer {
    /// Reads the files that the settings name. They are not read again later.
    pub fn new(
        settings: &MailSettings,
        url: Option<&SiteUrl>,
        zone: TimeZone,
        db: Db,
        voicemail: Arc<Voicemail>,
        due: Arc<Notify>,
        timing: MailTiming,
    ) -> Self {
        let provider = if settings.is_wanted {
            match Sender::new(settings, url) {
                Ok(sender) => Provider::Configured(Box::new(sender)),
                Err(problem) => {
                    warn!("no mail will be sent: {problem}");
                    Provider::Unusable
                }
            }
        } else {
            Provider::NotConfigured
        };
        Self {
            provider,
            failing: AtomicBool::new(false),
            writer: Writer {
                url: url.map(ToString::to_string).unwrap_or_default(),
                zone,
            },
            db,
            voicemail,
            due,
            timing,
            messages: Hourly::new(PER_EXTENSION, PER_SITE),
            asked: Hourly::new(ASKED_PER_EXTENSION, ASKED_PER_SITE),
            renewing: tokio::sync::Mutex::default(),
            complaints: Mutex::default(),
        }
    }

    /// Whether the settings say how. It may still fail.
    pub fn can_send(&self) -> bool {
        matches!(self.provider, Provider::Configured(_))
    }

    pub fn state(&self) -> MailState {
        match self.provider {
            Provider::NotConfigured => MailState::NotConfigured,
            Provider::Unusable => MailState::Failing,
            Provider::Configured(_) if self.failing.load(Ordering::Relaxed) => MailState::Failing,
            Provider::Configured(_) => MailState::Ready,
        }
    }

    /// Call this when there may be a new mail to send.
    pub fn look_soon(&self) {
        self.due.notify_one();
    }

    /// Runs until it is stopped from outside. The mails to all others wait.
    pub async fn run(self: Arc<Self>, receivers: Receivers) {
        if !matches!(self.provider, Provider::Configured(_)) {
            // What is to be mailed waits in the database until it is too old.
            return std::future::pending().await;
        }
        let first = self.timing.try_again;
        let mut line = Line {
            receivers,
            sending: JoinSet::new(),
            busy: HashMap::new(),
            backoff: Backoff::new(first, first * LONGEST_WAIT),
            paused: None,
            gone: 0,
        };
        loop {
            if let Err(error) = self.start_due(&mut line).await {
                self.complain(&format!("mails wait, because of the database: {error}"));
            }
            tokio::select! {
                Some(ended) = line.sending.join_next_with_id() => {
                    line.end(ended, self.timing.look_every);
                }
                () = self.due.notified() => {}
                () = sleep(self.timing.look_every) => {}
            }
        }
    }

    /// Starts to send what may go out now.
    async fn start_due(self: &Arc<Self>, line: &mut Line) -> Result<(), DbError> {
        let now = SystemTime::now();
        self.db.forget_notices(now, self.patience()).await?;
        while line.has_room() {
            let Some(job) = self.next(line).await? else {
                break;
            };
            let keys = job.keys();
            let mailer = self.clone();
            let task = line.sending.spawn(async move { mailer.send(job).await });
            line.busy.insert(task.id(), keys);
        }
        Ok(())
    }

    fn patience(&self) -> Patience {
        Patience {
            tries: TRIES,
            timeouts: TIMEOUTS,
            longest_wait: self.timing.try_again * LONGEST_WAIT,
        }
    }

    /// `None` if nothing may go out now. What is chosen counts towards the limits.
    async fn next(&self, line: &Line) -> Result<Option<Job>, DbError> {
        let (now, patience) = (SystemTime::now(), self.patience());
        let notices = self.db.due_notices(now, patience).await?;
        let mut notices = notices.into_iter();
        let notice = notices.find(|notice| {
            line.receivers.has(&notice.address) && !line.is_busy(Key::Notice(notice.id))
        });
        let mut due = self.db.due_mails(now, patience).await?;
        due.retain(|mail| {
            line.receivers == Receivers::Everyone && !line.is_busy(Key::Message(mail.message.id))
        });
        if let Some(notice) = notice {
            // One that fails every time must not keep the others waiting.
            if due.first().is_none_or(|mail| notice.tries <= mail.tries) {
                return Ok(Some(Job::Notice(notice)));
            }
        }
        Ok(self.choose(due))
    }

    fn choose(&self, due: Vec<DueMail>) -> Option<Job> {
        let now = Instant::now();
        let mut groups: Vec<(ExtensionId, Vec<DueMail>)> = Vec::new();
        for mail in due {
            let extension = mail.place.extension;
            match groups.iter_mut().find(|(of, _)| *of == extension) {
                Some((_, group)) => group.push(mail),
                None => groups.push((extension, vec![mail])),
            }
        }
        groups.into_iter().find_map(|(extension, mut mails)| {
            let job = match self.messages.left(extension, now) {
                0 => return None,
                // The last one that may go out says how many others there are.
                1 if mails.len() > 1 => Job::Many(mails),
                _ => Job::One(Box::new(mails.swap_remove(0))),
            };
            self.messages.count(extension, now);
            Some(job)
        })
    }

    async fn send(&self, job: Job) -> Outcome {
        let Provider::Configured(sender) = &self.provider else {
            return Outcome::NotTried;
        };
        let outcome = match job {
            Job::Notice(notice) => self.send_notice(sender, &notice).await,
            Job::One(mail) => self.send_one(sender, &mail).await,
            Job::Many(mails) => self.send_many(sender, &mails).await,
        };
        outcome.unwrap_or_else(|error| {
            self.complain(&format!("a mail waits, because of the database: {error}"));
            Outcome::NotTried
        })
    }

    async fn send_one(&self, sender: &Sender, mail: &DueMail) -> Result<Outcome, DbError> {
        // The mail server may have looked into the recording for too long.
        let recording = if mail.options.recording && mail.timeouts == 0 {
            self.recording(mail).await
        } else {
            None
        };
        let has_recording = recording.is_some();
        let (key, link) = mail.options.link.then(new_link).unzip();
        // Nothing that takes time may be between this and the mail server.
        let mails = std::slice::from_ref(mail);
        let claimed = self.claim(mails, has_recording, link.as_ref()).await?;
        if claimed.is_empty() {
            return Ok(Outcome::Gone);
        }
        let person = Person {
            name: &mail.name,
            number: &mail.number,
        };
        let letter = self
            .writer
            .message(person, &mail.message, key.as_ref(), recording);
        self.hand_over(sender, mail, &claimed, letter, has_recording)
            .await
    }

    /// One mail about messages that are all for the same extension.
    async fn send_many(&self, sender: &Sender, mails: &[DueMail]) -> Result<Outcome, DbError> {
        let claimed = self.claim(mails, false, None).await?;
        let Some(first) = mails.first().filter(|_| !claimed.is_empty()) else {
            return Ok(Outcome::Gone);
        };
        let person = Person {
            name: &first.name,
            number: &first.number,
        };
        let letter = self.writer.many(person, claimed.len());
        self.hand_over(sender, first, &claimed, letter, false).await
    }

    /// Books the try before the mail goes out, and says which of the messages it is still for.
    async fn claim(
        &self,
        mails: &[DueMail],
        has_recording: bool,
        link: Option<&NewLink>,
    ) -> Result<Vec<MessageId>, DbError> {
        let Some(first) = mails.first() else {
            return Ok(Vec::new());
        };
        let messages: Vec<MessageId> = mails.iter().map(|mail| mail.message.id).collect();
        let claimed = self.db.claim_mail(Claim {
            messages: &messages,
            to: &first.to,
            has_recording,
            link,
            next_try: self.after_timeout(),
        });
        let claimed = claimed.await;
        if claimed.as_ref().map_or(true, Vec::is_empty) {
            self.messages.give_back(first.place.extension);
        }
        claimed
    }

    /// `mail` is the first of those that the letter is about.
    async fn hand_over(
        &self,
        sender: &Sender,
        mail: &DueMail,
        claimed: &[MessageId],
        letter: Letter,
        has_recording: bool,
    ) -> Result<Outcome, DbError> {
        let sent = self.try_to_send(sender, &mail.to, letter).await;
        match sent {
            Ok(()) => self.db.mail_sent(claimed, has_recording).await?,
            // It counts as this already.
            Err(MailError::TimedOut) => {}
            Err(error) => {
                if error != MailError::Broken {
                    self.messages.give_back(mail.place.extension);
                }
                let next_try = self.after_failure(mail.tries);
                self.db.mail_refused(claimed, next_try).await?;
            }
        }
        Ok(outcome_of(sent))
    }

    async fn send_notice(&self, sender: &Sender, notice: &DueNotice) -> Result<Outcome, DbError> {
        let after_timeout = self.after_timeout();
        if !self.db.claim_notice(notice.id, after_timeout).await? {
            return Ok(Outcome::Gone);
        }
        let letter = Letter {
            subject: notice.subject.clone(),
            text: notice.text.clone(),
            recording: None,
        };
        let sent = self.try_to_send(sender, &notice.address, letter).await;
        match sent {
            Ok(()) => self.db.notice_sent(notice.id).await?,
            Err(MailError::TimedOut) => {}
            Err(_) => {
                let next_try = self.after_failure(notice.tries);
                self.db.notice_refused(notice.id, next_try).await?;
            }
        }
        Ok(outcome_of(sent))
    }

    async fn try_to_send(
        &self,
        sender: &Sender,
        to: &MailAddress,
        letter: Letter,
    ) -> Result<(), MailError> {
        let (connect, within) = (self.timing.connect, self.timing.send);
        let sent = sender.send(to, letter, connect, within).await;
        self.note(sent);
        sent
    }

    fn after_timeout(&self) -> SystemTime {
        SystemTime::now() + self.timing.try_again * AFTER_TIMEOUT
    }

    /// `tries` is how often it had been tried before.
    fn after_failure(&self, tries: u32) -> SystemTime {
        SystemTime::now() + self.wait_after(tries)
    }

    fn wait_after(&self, tries: u32) -> Duration {
        let times = 2u32.checked_pow(tries).unwrap_or(LONGEST_WAIT);
        self.timing.try_again * times.min(LONGEST_WAIT)
    }

    /// `None` if it cannot be read or is too large. The mail goes out without it.
    async fn recording(&self, mail: &DueMail) -> Option<Vec<u8>> {
        let recording = self.voicemail.open(&mail.place).await.ok()?;
        let len = recording.len();
        if len > LARGEST_RECORDING {
            return None;
        }
        recording.read(0, usize::try_from(len).ok()?).await.ok()
    }

    /// Sends a mail to try out the address. If it is not confirmed yet, the mail has the link for
    /// that.
    pub async fn send_test(&self, number: &ExtensionNumber) -> Result<(), MailTrouble> {
        let target = self.db.confirm_target(number).await?;
        let to = target.to.ok_or(MailTrouble::NoAddress)?;
        let sender = self.sender()?;
        self.ask(target.extension)?;
        let person = Person {
            name: &target.name,
            number,
        };
        let letter = if target.confirmed {
            self.writer.test(person)
        } else {
            let (key, link) = new_link();
            if !self.db.offer_confirmation(number, &to, &link).await? {
                // It was changed or confirmed in this moment.
                return Err(MailTrouble::Failed);
            }
            self.writer.confirm(person, &key)
        };
        self.send_now(sender, &to, letter).await
    }

    /// Mails a new link in the place of this one, to the address that now gets mail about this
    /// extension. The old one works until then.
    pub async fn renew(&self, key: &SecretHash) -> Result<(), MailTrouble> {
        let linked = self.db.linked_message(key, true).await?;
        let (to, _) = linked.mail.ok_or(MailTrouble::NoAddress)?;
        let sender = self.sender()?;
        let Ok(_renewing) = self.renewing.try_lock() else {
            return Err(MailTrouble::TooMany(self.timing.send_now));
        };
        self.ask(linked.place.extension)?;
        let person = Person {
            name: &linked.name,
            number: &linked.number,
        };
        let (new, link) = new_link();
        let letter = self
            .writer
            .message(person, &linked.message, Some(&new), None);
        self.send_now(sender, &to, letter).await?;
        if self.db.replace_link(key, &to, &link).await? {
            Ok(())
        } else {
            // Its link does not work, which is right: the old one was ended.
            Err(DbError::InvalidLink.into())
        }
    }

    /// Sends this one at once and past the database, which may be what the mail is about.
    pub async fn send_letter(&self, to: &MailAddress, letter: Letter) -> Result<(), MailTrouble> {
        self.send_now(self.sender()?, to, letter).await
    }

    fn sender(&self) -> Result<&Sender, MailTrouble> {
        match &self.provider {
            Provider::Configured(sender) => Ok(sender),
            Provider::NotConfigured | Provider::Unusable => Err(MailTrouble::NotConfigured),
        }
    }

    fn ask(&self, extension: ExtensionId) -> Result<(), MailTrouble> {
        let taken = self.asked.take(extension, Instant::now());
        taken.map_err(MailTrouble::TooMany)
    }

    async fn send_now(
        &self,
        sender: &Sender,
        to: &MailAddress,
        letter: Letter,
    ) -> Result<(), MailTrouble> {
        let (connect, within) = (self.timing.connect, self.timing.send_now);
        let sent = sender.send(to, letter, connect, within).await;
        self.note(sent);
        sent.map_err(|_| MailTrouble::Failed)
    }

    /// For the status and the log.
    fn note(&self, sent: Result<(), MailError>) {
        let was_failing = self.failing.swap(sent.is_err(), Ordering::Relaxed);
        match sent {
            Err(error) => self.complain(&format!("a mail was not sent: {error}")),
            Ok(()) if was_failing => info!("mails can be sent again"),
            Ok(()) => {}
        }
    }

    fn complain(&self, problem: &str) {
        let complaints = self.complaints.lock();
        complaints
            .unwrap_or_else(PoisonError::into_inner)
            .add(problem);
    }
}

fn outcome_of(sent: Result<(), MailError>) -> Outcome {
    if sent.is_err_and(MailError::is_general) {
        Outcome::General
    } else {
        Outcome::Done
    }
}

fn new_link() -> (LinkKey, NewLink) {
    let key = LinkKey::generate();
    let link = NewLink {
        key: SecretHash::of(key.expose()),
        expires_at: SystemTime::now() + LINK_LIFE,
    };
    (key, link)
}
