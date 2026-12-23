//! A small site for tests: a database, the files of Asterisk, and an Asterisk that does with them
//! what it is asked to.

use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use tempfile::TempDir;
use tokio::{
    sync::{self, Notify, mpsc, watch},
    task::JoinHandle,
    time::{sleep, timeout},
};

use super::{
    Keeper, Voicemail, VoicemailRules, VoicemailTiming,
    sample::{Sample, move_message, remove_message},
};
use crate::{
    ami::{
        BoxFuture, Changed, Control, ControlError, MailboxChanged, MessageChange, Module, Status,
    },
    apply::{Applier, ApplyTiming},
    db::{Caller, Db, Message, NewDevice, NewLink, VoicemailChange},
    generated::GeneratedFiles,
    push::Reach,
    types::{
        DeviceUsername, DisplayName, ExtensionNumber, MailAddress, MailboxId, SecretHash,
        SipDigest, SipPassword,
    },
};

pub const FAST: VoicemailTiming = VoicemailTiming {
    // Long enough that only a hint or a wish can explain an earlier look.
    look_every: Duration::from_secs(60),
    pause: Duration::from_millis(1),
};

pub struct Asterisk {
    volume: PathBuf,
    pub status: watch::Sender<Status>,
    /// Mailboxes that someone is listening to.
    pub listening: Mutex<HashSet<MailboxId>>,
    pub asked: Mutex<Vec<MessageChange>>,
}

impl Control for Asterisk {
    fn reload(&self, _: Module) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async { Ok(()) })
    }

    fn change_message(
        &self,
        change: MessageChange,
    ) -> BoxFuture<'_, Result<Changed, ControlError>> {
        Box::pin(async move {
            if *self.status.borrow() == Status::Unreachable {
                return Err(ControlError::Unreachable);
            }
            let listening = lock(&self.listening).contains(&change.mailbox);
            lock(&self.asked).push(change.clone());
            if listening {
                return Ok(Changed::NotNow);
            }
            let mailbox = self.volume.join("boxes").join(change.mailbox.as_str());
            let (from, message) = (change.folder.name(), change.message.as_str());
            let is_done = match change.to {
                Some(to) => move_message(&mailbox, from, message, to.name()),
                None => remove_message(&mailbox, from, message),
            };
            Ok(if is_done {
                Changed::Done
            } else {
                Changed::Failed
            })
        })
    }

    fn renew_rights(&self) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async { Ok(()) })
    }

    fn status(&self) -> watch::Receiver<Status> {
        self.status.subscribe()
    }
}

pub fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Office {
    pub dir: TempDir,
    pub db: Db,
    pub asterisk: Arc<Asterisk>,
    pub applier: Applier,
    pub voicemail: Arc<Voicemail>,
    /// Told when there are messages to be mailed.
    pub mail: Arc<Notify>,
    pub hints: mpsc::Sender<MailboxChanged>,
    waiting: Arc<sync::Mutex<mpsc::Receiver<MailboxChanged>>>,
}

impl Office {
    pub async fn new() -> Self {
        Self::with(rules()).await
    }

    pub async fn with(rules: VoicemailRules) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let volume = dir.path().join("voicemail");
        std::fs::create_dir_all(volume.join("boxes")).unwrap();
        let db = Db::open(&dir.path().join("test.db")).await.unwrap();
        let asterisk = Arc::new(Asterisk {
            volume: volume.clone(),
            status: watch::channel(Status::Connected).0,
            listening: Mutex::default(),
            asked: Mutex::default(),
        });
        let (applier, _) = Applier::start(
            db.clone(),
            GeneratedFiles::new(dir.path().join("generated")).unwrap(),
            "abab".into(),
            Reach {
                apns: false,
                fcm: false,
            },
            asterisk.clone(),
            ApplyTiming::default(),
        )
        .await
        .unwrap();
        let (hints, waiting) = mpsc::channel(16);
        Self {
            dir,
            db,
            asterisk,
            applier,
            voicemail: Arc::new(Voicemail::new(VoicemailRules {
                dir: volume,
                ..rules
            })),
            mail: Arc::default(),
            hints,
            waiting: Arc::new(sync::Mutex::new(waiting)),
        }
    }

    pub fn keep(&self) -> JoinHandle<()> {
        let keeper = Keeper {
            voicemail: self.voicemail.clone(),
            db: self.db.clone(),
            applier: self.applier.clone(),
            control: self.asterisk.clone(),
            mail: self.mail.clone(),
            timing: FAST,
        };
        tokio::spawn(keeper.run(self.waiting.clone()))
    }

    /// Adds an extension with a desk phone. Voicemail is on.
    pub async fn add(&self, extension: &str) -> (MailboxId, DeviceUsername) {
        let username = DeviceUsername::generate();
        let digest = SipDigest::new(&username, &SipPassword::generate());
        let device = NewDevice {
            username: &username,
            digest: &digest,
        };
        let (by, name) = (Caller::admin(), DisplayName::parse("Reception").unwrap());
        self.db
            .create_extension(&by, &number(extension), &name, device)
            .await
            .unwrap();
        let extensions = self.db.extensions().await.unwrap().extensions;
        let mut found = extensions.into_iter();
        let found = found.find(|e| e.number.as_str() == extension).unwrap();
        (found.mailbox.unwrap().id, username)
    }

    /// Has mail about messages sent to this address, as if its owner had confirmed it.
    pub async fn mail_to(&self, extension: &str, to: &str, change: VoicemailChange) {
        let (by, to) = (Caller::admin(), MailAddress::parse(to).unwrap());
        let number = number(extension);
        let change = VoicemailChange {
            mail_to: Some(Some(to.clone())),
            ..change
        };
        let changed = self.db.change_voicemail(&by, &number, &change);
        changed.await.unwrap();
        let link = NewLink {
            key: SecretHash::of(extension),
            expires_at: SystemTime::now() + super::DAY,
        };
        let offered = self.db.offer_confirmation(&number, &to, &link);
        assert!(offered.await.unwrap());
        self.db.confirm_mail(&by, &link.key).await.unwrap();
    }

    pub fn folder(&self, mailbox: &MailboxId, folder: &str) -> PathBuf {
        let boxes = self.dir.path().join("voicemail/boxes");
        boxes.join(mailbox.as_str()).join(folder)
    }

    /// Someone leaves a message.
    pub fn leave(&self, mailbox: &MailboxId, sample: &Sample) {
        let folder = self.folder(mailbox, "INBOX");
        let texts = std::fs::read_dir(&folder).map_or(0, |files| files.count() / 2);
        sample.put(&folder, texts.try_into().unwrap()).unwrap();
    }

    pub async fn messages(&self, extension: &str) -> Vec<Message> {
        self.db.voicemail(&number(extension)).await.unwrap().1
    }

    /// The actions in the record, newest first.
    pub async fn record(&self) -> Vec<String> {
        let (entries, _) = self.db.audit(None, 100).await.unwrap();
        entries.into_iter().map(|entry| entry.action).collect()
    }
}

/// The disk that tests run on may have less space free than a site should have.
pub fn rules() -> VoicemailRules {
    VoicemailRules {
        free_to_record: 1,
        free_to_move: 1,
        ..VoicemailRules::default()
    }
}

pub fn number(text: &str) -> ExtensionNumber {
    ExtensionNumber::parse(text).unwrap()
}

/// So many seconds ago, as Asterisk writes it.
pub fn ago(seconds: u64) -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    now.as_secs() - seconds
}

/// Waits until something is the case.
pub async fn until<T, F: Future<Output = Option<T>>>(what: impl Fn() -> F) -> T {
    let wait = async {
        loop {
            if let Some(found) = what().await {
                return found;
            }
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(Duration::from_secs(20), wait)
        .await
        .expect("it happens in time")
}
