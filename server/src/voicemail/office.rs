//! A small site for tests: a database, the files of the engine, and somebody who does with them
//! what the engine will do.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use tempfile::TempDir;
use tokio::{
    sync::Notify,
    task::JoinHandle,
    time::{sleep, timeout},
};

use super::{
    CarryOut, Keeper, NotDone, Voicemail, VoicemailRules, VoicemailTiming, keeper::BoxFuture,
};
use crate::{
    db::{Caller, Db, Message, NewDevice, NewLink, Task, VoicemailChange},
    types::{
        DeviceId, DisplayName, ExtensionId, ExtensionNumber, MailAddress, MessageId, SecretHash,
        SipDigest, new_device_id, new_password,
    },
};

pub const FAST: VoicemailTiming = VoicemailTiming {
    // Long enough that only a wish can explain an earlier look.
    look_every: Duration::from_secs(60),
    try_again: Duration::from_millis(20),
    pause: Duration::from_millis(1),
};

/// Changes the files as `docs/ARCHITECTURE.md` says.
pub struct Hands {
    volume: PathBuf,
    pub is_away: AtomicBool,
    /// Refuses to delete a mailbox, as with a file that cannot be deleted.
    pub keeps_mailboxes: AtomicBool,
    pub done: Mutex<Vec<Task>>,
}

impl CarryOut for Hands {
    fn carry_out(&self, task: Task) -> BoxFuture<'_, Result<(), NotDone>> {
        Box::pin(async move {
            if self.is_away.load(Ordering::Relaxed) {
                return Err(NotDone::Unreachable);
            }
            let folder = |extension: ExtensionId| self.volume.join(extension.to_string());
            let result = match task {
                Task::MarkHeard(extension, message) => mark_heard(&folder(extension), message),
                Task::Delete(extension, message) => {
                    delete(&folder(extension), message);
                    Ok(())
                }
                Task::Erase(_) if self.keeps_mailboxes.load(Ordering::Relaxed) => {
                    return Err(NotDone::Failed("a file cannot be deleted".into()));
                }
                Task::Erase(extension) => match fs::remove_dir_all(folder(extension)) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                    result => result,
                },
            };
            result.map_err(|error| NotDone::Failed(error.to_string().into()))?;
            lock(&self.done).push(task);
            Ok(())
        })
    }
}

fn mark_heard(mailbox: &Path, message: MessageId) -> io::Result<()> {
    let path = mailbox.join(format!("{message}.json"));
    let text = fs::read_to_string(&path)?;
    let new = mailbox.join("new");
    fs::write(&new, text.replace("\"heard\":false", "\"heard\":true"))?;
    fs::rename(new, path)
}

/// The engine is asked to, or a file is lost.
pub fn delete(mailbox: &Path, message: MessageId) {
    for kind in ["json", "wav"] {
        let _ = fs::remove_file(mailbox.join(format!("{message}.{kind}")));
    }
}

/// A message as the engine writes it. The ID and the time come from its number.
#[derive(Debug, Clone)]
pub struct Sample {
    pub id: MessageId,
    /// Seconds since 1970.
    pub left_at: u64,
    pub seconds: u32,
    pub number: Option<&'static str>,
    pub device: Option<DeviceId>,
    pub heard: bool,
}

impl Sample {
    pub fn new(left_at: u64, n: u32) -> Self {
        Self {
            id: message_id(n),
            left_at,
            seconds: 2,
            number: Some("0299990000"),
            device: None,
            heard: false,
        }
    }

    pub fn text(&self) -> String {
        let left_at = SystemTime::UNIX_EPOCH + Duration::from_secs(self.left_at);
        serde_json::json!({
            "left_at": ::types::Timestamp::try_from(left_at).unwrap(),
            "seconds": self.seconds,
            "number": self.number,
            "device": self.device.as_ref().map(DeviceId::as_str),
            "heard": self.heard,
        })
        .to_string()
    }

    pub fn put(&self, mailbox: &Path) {
        fs::create_dir_all(mailbox).unwrap();
        let path = |kind| mailbox.join(format!("{}.{kind}", self.id));
        fs::write(path("wav"), recording(self.seconds)).unwrap();
        fs::write(path("json"), self.text()).unwrap();
    }
}

pub fn message_id(n: u32) -> MessageId {
    MessageId::parse(&format!("{n:032x}")).unwrap()
}

pub fn extension_id(n: u32) -> ExtensionId {
    ExtensionId::parse(&format!("{n:032x}")).unwrap()
}

/// So many seconds of a quiet rising sound, with 16 bit and 8 kHz.
pub fn recording(seconds: u32) -> Vec<u8> {
    let bytes = seconds * 16_000;
    let mut file = Vec::new();
    file.extend(b"RIFF");
    file.extend((bytes + 36).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    // One channel of plain samples.
    file.extend(1u16.to_le_bytes());
    file.extend(1u16.to_le_bytes());
    file.extend(8_000u32.to_le_bytes());
    file.extend(16_000u32.to_le_bytes());
    file.extend(2u16.to_le_bytes());
    file.extend(16u16.to_le_bytes());
    file.extend(b"data");
    file.extend(bytes.to_le_bytes());
    file.extend((0..bytes / 2).flat_map(|n| u16::try_from(n % 1_000).unwrap().to_le_bytes()));
    file
}

pub fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Office {
    pub dir: TempDir,
    pub db: Db,
    pub hands: Arc<Hands>,
    pub voicemail: Arc<Voicemail>,
    /// Told when there are messages to be mailed.
    pub mail: Arc<Notify>,
}

impl Office {
    pub async fn new() -> Self {
        Self::with(rules()).await
    }

    pub async fn with(rules: VoicemailRules) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let volume = dir.path().join("voicemail");
        fs::create_dir_all(&volume).unwrap();
        let db = Db::open(&dir.path().join("test.db")).await.unwrap();
        Self {
            dir,
            db,
            hands: Arc::new(Hands {
                volume: volume.clone(),
                is_away: AtomicBool::new(false),
                keeps_mailboxes: AtomicBool::new(false),
                done: Mutex::default(),
            }),
            voicemail: Arc::new(Voicemail::new(VoicemailRules {
                dir: volume,
                ..rules
            })),
            mail: Arc::default(),
        }
    }

    pub fn keep(&self) -> JoinHandle<()> {
        let keeper = Keeper {
            voicemail: self.voicemail.clone(),
            db: self.db.clone(),
            engine: self.hands.clone(),
            mail: self.mail.clone(),
            timing: FAST,
        };
        tokio::spawn(keeper.run())
    }

    /// Adds an extension with a desk phone. Voicemail is on.
    pub async fn add(&self, extension: &str) -> (ExtensionId, DeviceId) {
        let username = new_device_id();
        let digest = SipDigest::new(&username, &new_password());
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
        (found.id, username)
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

    pub fn folder(&self, extension: ExtensionId) -> PathBuf {
        let volume = self.dir.path().join("voicemail");
        volume.join(extension.to_string())
    }

    /// Someone leaves a message.
    pub fn leave(&self, extension: ExtensionId, sample: &Sample) {
        sample.put(&self.folder(extension));
    }

    pub async fn messages(&self, extension: &str) -> Vec<Message> {
        self.db.voicemail(&number(extension)).await.unwrap().1
    }

    /// The actions in the record, newest first.
    pub async fn record(&self) -> Vec<String> {
        let (entries, _) = self.db.audit(None, None, 100).await.unwrap();
        entries.into_iter().map(|entry| entry.action).collect()
    }
}

/// The disk that tests run on may have less space free than a site should have.
pub fn rules() -> VoicemailRules {
    VoicemailRules {
        is_available: true,
        free_to_record: 1,
        ..VoicemailRules::default()
    }
}

pub fn number(text: &str) -> ExtensionNumber {
    ExtensionNumber::parse(text).unwrap()
}

/// So many seconds ago, in seconds since 1970.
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
