//! Mail about new messages.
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
    collections::VecDeque,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use jiff::tz::TimeZone;
use thiserror::Error;
use tokio::{sync::Notify, time::sleep};
use tracing::{info, warn};

pub use self::settings::{
    Encryption, MAIL_FROM, MailServer, MailSettings, SMTP_CA_FILE, SMTP_PASSWORD_FILE, SMTP_SERVER,
    SMTP_TLS, SMTP_USER,
};
use self::{
    letter::{Letter, Person, Writer},
    limit::Hourly,
    sender::{MailError, Sender},
};
/// Mail is in the same three states as pushes.
pub use crate::push::PushState as MailState;
use crate::{
    complaints::Complaints,
    db::{AddressGone, Db, DbError, DueMail, NewLink},
    signin::site::SiteUrl,
    types::{ExtensionNumber, LinkKey, MailAddress, MailboxId, MessageId, SecretHash},
    voicemail::Voicemail,
};

/// How many mails about messages may go out in an hour.
const PER_MAILBOX: usize = 10;
const PER_SITE: usize = 100;
/// The same for what someone asks for. It does not take anything from the others.
const ASKED_PER_MAILBOX: usize = 10;
const ASKED_PER_SITE: usize = 50;

/// How long a link works.
const LINK_LIFE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Many mail servers refuse more than this.
const LARGEST_RECORDING: u64 = 10_000_000;
/// To go into a mail, a recording is read in one piece.
const LONGEST_WAIT: u32 = 60;
/// With waits of 1, 2, 4, 8, 16, 32 and then always 60 minutes, this is a day and 3 minutes.
const TRIES: u32 = 29;

/// How many notices wait to be sent. They are kept only in memory.
const NOTICES: usize = 100;

#[derive(Debug, Clone)]
pub struct MailTiming {
    /// How often to look for mails that have to be tried again.
    pub look_every: Duration,
    /// For handing over one mail.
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
            send: Duration::from_secs(60),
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

/// Someone whose address was replaced.
struct Notice {
    gone: AddressGone,
    tries: u32,
    next_try: SystemTime,
}

/// What goes out next.
enum Next {
    One(Box<DueMail>),
    /// More than may go out one by one. They are all for the same mailbox.
    Many(Vec<DueMail>),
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
    notices: Mutex<VecDeque<Notice>>,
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
            messages: Hourly::new(PER_MAILBOX, PER_SITE),
            asked: Hourly::new(ASKED_PER_MAILBOX, ASKED_PER_SITE),
            notices: Mutex::default(),
            renewing: tokio::sync::Mutex::default(),
            complaints: Mutex::default(),
        }
    }

    pub fn state(&self) -> MailState {
        match self.provider {
            Provider::NotConfigured => MailState::NotConfigured,
            Provider::Unusable => MailState::Failing,
            Provider::Configured(_) if self.failing.load(Ordering::Relaxed) => MailState::Failing,
            Provider::Configured(_) => MailState::Ready,
        }
    }

    /// Runs until it is stopped from outside.
    pub async fn run(self: Arc<Self>) {
        let Provider::Configured(sender) = &self.provider else {
            // Messages for the mail wait in the database, and are given up when they are too old.
            return std::future::pending().await;
        };
        loop {
            self.send_notices(sender).await;
            if let Err(error) = self.send_due(sender).await {
                self.complain(&format!("mails wait, because of the database: {error}"));
            }
            tokio::select! {
                () = self.due.notified() => {}
                () = sleep(self.timing.look_every) => {}
            }
        }
    }

    /// Sends what may go out now.
    async fn send_due(&self, sender: &Sender) -> Result<(), DbError> {
        // From the database again after every mail, because sending one can take a while.
        while let Some(next) = self.next(self.db.due_mails(SystemTime::now()).await?) {
            let sent = match next {
                Next::One(mail) => self.send_one(sender, *mail).await?,
                Next::Many(mails) => self.send_many(sender, &mails).await?,
            };
            if sent.is_err_and(MailError::is_general) {
                // The others would only wait for the same answer.
                let others = self.db.due_mails(SystemTime::now()).await?;
                self.book(&others).await?;
                break;
            }
        }
        Ok(())
    }

    /// `None` if nothing may go out now.
    fn next(&self, due: Vec<DueMail>) -> Option<Next> {
        let now = Instant::now();
        let mut groups: Vec<Vec<DueMail>> = Vec::new();
        for mail in due {
            let mailbox = &mail.place.mailbox;
            let group = groups.iter_mut().find(|g| g[0].place.mailbox == *mailbox);
            match group {
                Some(group) => group.push(mail),
                None => groups.push(vec![mail]),
            }
        }
        groups.into_iter().find_map(|mut mails| {
            let left = self.messages.left(&mails[0].place.mailbox, now);
            match left {
                0 => None,
                // The last one that may go out says how many others there are.
                1 if mails.len() > 1 => Some(Next::Many(mails)),
                _ => Some(Next::One(Box::new(mails.swap_remove(0)))),
            }
        })
    }

    async fn send_one(
        &self,
        sender: &Sender,
        mail: DueMail,
    ) -> Result<Result<(), MailError>, DbError> {
        let person = Person {
            name: &mail.name,
            number: &mail.number,
        };
        let recording = if mail.options.recording {
            self.recording(&mail).await
        } else {
            None
        };
        let is_with_recording = recording.is_some();
        let mut key = None;
        if mail.options.link {
            // The link has to work when the mail arrives.
            let (new, link) = new_link();
            if !self
                .db
                .start_link(&mail.message.id, &mail.to, &link)
                .await?
            {
                // Something has changed in this moment.
                self.book(std::slice::from_ref(&mail)).await?;
                return Ok(Ok(()));
            }
            key = Some(new);
        }
        let letter = self
            .writer
            .message(person, &mail.message, key.as_ref(), recording);
        let mails = std::slice::from_ref(&mail);
        self.hand_over(sender, mails, letter, is_with_recording)
            .await
    }

    async fn send_many(
        &self,
        sender: &Sender,
        mails: &[DueMail],
    ) -> Result<Result<(), MailError>, DbError> {
        let person = Person {
            name: &mails[0].name,
            number: &mails[0].number,
        };
        let letter = self.writer.many(person, mails.len());
        self.hand_over(sender, mails, letter, false).await
    }

    /// Sends one letter about these messages, which are all for the same mailbox.
    async fn hand_over(
        &self,
        sender: &Sender,
        mails: &[DueMail],
        letter: Letter,
        is_with_recording: bool,
    ) -> Result<Result<(), MailError>, DbError> {
        // Before it goes out. If the database cannot be written to, this fails and nobody gets the
        // same mail again and again.
        self.book(mails).await?;
        let sent = sender.send(&mails[0].to, letter, self.timing.send).await;
        self.note(sent);
        // Without an answer, it may have arrived.
        if matches!(sent, Ok(()) | Err(MailError::TimedOut)) {
            let mailbox = &mails[0].place.mailbox;
            self.messages.count(mailbox, Instant::now());
        }
        if sent.is_ok() {
            let ids: Vec<MessageId> = mails.iter().map(|mail| mail.message.id.clone()).collect();
            self.db.mail_sent(&ids, is_with_recording).await?;
        }
        Ok(sent)
    }

    /// Writes down that these mails have failed once more, which is so until one has been sent.
    async fn book(&self, mails: &[DueMail]) -> Result<(), DbError> {
        let now = SystemTime::now();
        let mails: Vec<_> = mails
            .iter()
            .map(|mail| (mail.message.id.clone(), self.next_try(mail.tries, now)))
            .collect();
        self.db.mail_failed(&mails).await
    }

    fn next_try(&self, tries: u32, now: SystemTime) -> Option<SystemTime> {
        let times = 2u32.checked_pow(tries).unwrap_or(LONGEST_WAIT);
        (tries < TRIES).then(|| now + self.timing.try_again * times.min(LONGEST_WAIT))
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

    /// Tells the old address that mail goes elsewhere now. If that was not the owner's wish, this
    /// is how they find out.
    pub fn tell_of_change(&self, gone: AddressGone) {
        if !matches!(self.provider, Provider::Configured(_)) {
            return;
        }
        let mut notices = self.notices.lock().unwrap_or_else(PoisonError::into_inner);
        if notices.len() < NOTICES {
            notices.push_back(Notice {
                gone,
                tries: 0,
                next_try: SystemTime::UNIX_EPOCH,
            });
            self.due.notify_one();
        } else {
            self.complain("too many addresses were changed, so one was not told");
        }
    }

    async fn send_notices(&self, sender: &Sender) {
        loop {
            let now = SystemTime::now();
            let next = {
                let mut notices = self.notices.lock().unwrap_or_else(PoisonError::into_inner);
                let next = notices.iter().position(|notice| notice.next_try <= now);
                next.and_then(|next| notices.remove(next))
            };
            let Some(mut notice) = next else {
                return;
            };
            let person = Person {
                name: &notice.gone.name,
                number: &notice.gone.number,
            };
            let letter = self.writer.moved(person);
            let to = &notice.gone.address;
            let sent = sender.send(to, letter, self.timing.send).await;
            self.note(sent);
            if sent.is_err()
                && let Some(next_try) = self.next_try(notice.tries, SystemTime::now())
            {
                notice.tries += 1;
                notice.next_try = next_try;
                let mut notices = self.notices.lock().unwrap_or_else(PoisonError::into_inner);
                notices.push_back(notice);
            }
            if sent.is_err_and(MailError::is_general) {
                return;
            }
        }
    }

    /// Sends a mail to try out the address. If it is not confirmed yet, the mail has the link for
    /// that.
    pub async fn send_test(&self, number: &ExtensionNumber) -> Result<(), MailTrouble> {
        let target = self.db.confirm_target(number).await?;
        let to = target.to.ok_or(MailTrouble::NoAddress)?;
        let sender = self.sender()?;
        self.ask(&target.mailbox)?;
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

    /// Mails a new link in the place of this one, to the address that mail about this mailbox goes
    /// to now. The old one works until then.
    pub async fn renew(&self, key: &SecretHash) -> Result<(), MailTrouble> {
        let linked = self.db.linked_message(key, true).await?;
        let (to, _) = linked.mail.ok_or(MailTrouble::NoAddress)?;
        let sender = self.sender()?;
        let Ok(_renewing) = self.renewing.try_lock() else {
            return Err(MailTrouble::TooMany(self.timing.send_now));
        };
        self.ask(&linked.place.mailbox)?;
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

    fn sender(&self) -> Result<&Sender, MailTrouble> {
        match &self.provider {
            Provider::Configured(sender) => Ok(sender),
            Provider::NotConfigured | Provider::Unusable => Err(MailTrouble::NotConfigured),
        }
    }

    fn ask(&self, mailbox: &MailboxId) -> Result<(), MailTrouble> {
        let taken = self.asked.take(mailbox, Instant::now());
        taken.map_err(MailTrouble::TooMany)
    }

    async fn send_now(
        &self,
        sender: &Sender,
        to: &MailAddress,
        letter: Letter,
    ) -> Result<(), MailTrouble> {
        let sent = sender.send(to, letter, self.timing.send_now).await;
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

fn new_link() -> (LinkKey, NewLink) {
    let key = LinkKey::generate();
    let link = NewLink {
        key: SecretHash::of(key.expose()),
        expires_at: SystemTime::now() + LINK_LIFE,
    };
    (key, link)
}
