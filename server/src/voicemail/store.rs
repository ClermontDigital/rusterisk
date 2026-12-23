//! The files that the engine keeps messages in.
//!
//! ```text
//! <mailbox>/greeting.wav
//! <mailbox>/<message>.wav
//! <mailbox>/<message>.json    written last, so a message without it is none yet
//! ```
//!
//! Callers have a say in what is in them, and a volume can come from a backup or from someone's
//! hands. So nothing here follows a link, reads more than a message can have, or trusts a name.
//!
//! A disk can hang. All of this therefore runs on threads of its own, and whoever asked is told
//! after a while.

use std::{
    fs::File,
    io::{self, Read},
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use ::types::Timestamp;

use rustix::{
    fs::{AtFlags, FileType, Mode, OFlags, fstatvfs, openat, statat},
    io::Errno,
};
use serde::Deserialize;
use thiserror::Error;
use tokio::{sync::Semaphore, task::spawn_blocking, time::timeout};

use crate::{
    db::{Found, FoundMessage},
    types::{CallerNumber, DeviceId, MailboxId, MessageId},
};

/// The engine writes about 200 bytes.
const LARGEST_TEXT: u64 = 4 * 1024;
/// The longest recording is about a third of this.
const LARGEST_RECORDING: u64 = 16_000_000;
/// Far more than there can be in a folder.
const MOST_NAMES: usize = 10_000;

/// How long to wait for the disk.
const PATIENCE: Duration = Duration::from_secs(10);
/// How many can be reading at once. If the disk hangs, this is how many threads that takes.
const READERS: usize = 8;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("{what} cannot be read: {source}")]
    Io {
        what: &'static str,
        source: io::Error,
    },
    #[error("the volume is empty, although there are messages")]
    Empty,
    #[error("there are too many files")]
    TooMany,
    #[error("the recording is too large")]
    TooLarge,
    #[error("the disk does not answer")]
    Slow,
    #[error("reading stopped unexpectedly")]
    Stopped,
    #[error("the message is not there any more")]
    Gone,
}

fn reading(what: &'static str) -> impl Fn(io::Error) -> StoreError {
    move |source| StoreError::Io { what, source }
}

/// Everything there is at one moment.
#[derive(Debug, Default)]
pub struct Scan {
    pub found: Found,
    /// What the files take together.
    pub bytes: u64,
    /// What is free on the disk.
    pub free: u64,
    /// The disk refused to give something.
    pub is_unreadable: bool,
    /// For the log. Nothing in here comes from a caller.
    pub problems: Vec<String>,
}

#[derive(Clone)]
pub struct Store {
    dir: Arc<Path>,
    /// Only one looks at everything, however long it takes.
    scans: Disk,
    reads: Disk,
}

impl Store {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir: dir.into(),
            scans: Disk::new(1, PATIENCE),
            reads: Disk::new(READERS, PATIENCE),
        }
    }

    /// Looks at everything. If messages are expected, a volume without any mailbox is taken for
    /// one that is not mounted.
    pub async fn scan(&self, expects_messages: bool) -> Result<Scan, StoreError> {
        let dir = self.dir.clone();
        self.scans.run(move || scan(&dir, expects_messages)).await
    }

    pub async fn open(
        &self,
        mailbox: MailboxId,
        message: MessageId,
    ) -> Result<Recording, StoreError> {
        let dir = self.dir.clone();
        let open = self.reads.run(move || open(&dir, mailbox, message));
        let (file, len) = open.await?;
        Ok(Recording {
            file: Arc::new(file),
            len,
            reads: self.reads.clone(),
        })
    }
}

/// The recording of one message. It can be read to its end, even if the engine deletes it.
#[derive(Clone)]
pub struct Recording {
    file: Arc<File>,
    len: u64,
    reads: Disk,
}

impl Recording {
    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub async fn read(&self, from: u64, bytes: usize) -> Result<Vec<u8>, StoreError> {
        let file = self.file.clone();
        self.reads
            .run(move || {
                let mut part = vec![0; bytes];
                file.read_exact_at(&mut part, from)
                    .map_err(reading("the recording"))?;
                Ok(part)
            })
            .await
    }
}

/// Runs work on the disk, for so many at once. If the disk hangs, the threads that wait for it
/// keep their places, so there are never more of them.
#[derive(Clone)]
struct Disk {
    places: Arc<Semaphore>,
    patience: Duration,
}

impl Disk {
    fn new(places: usize, patience: Duration) -> Self {
        Self {
            places: Arc::new(Semaphore::new(places)),
            patience,
        }
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        let run = async {
            let place = self.places.clone().acquire_owned().await;
            let place = place.map_err(|_| StoreError::Stopped)?;
            let work = spawn_blocking(move || {
                let _place = place;
                work()
            });
            work.await.map_err(|_| StoreError::Stopped)?
        };
        timeout(self.patience, run)
            .await
            .map_err(|_| StoreError::Slow)?
    }
}

/// An open folder. What is in it is opened from here, so nobody can swap a part of the path.
struct Dir(File);

enum Opened {
    File(File),
    Missing,
    /// A link, a folder, or something else that the engine does not make.
    Other,
}

impl Dir {
    fn root(path: &Path) -> io::Result<Self> {
        // This one may be a link: whoever runs this service has chosen it.
        let dir = File::open(path)?;
        if dir.metadata()?.is_dir() {
            Ok(Self(dir))
        } else {
            Err(io::ErrorKind::NotADirectory.into())
        }
    }

    fn open(&self, name: &str, flags: OFlags) -> Result<File, Errno> {
        // Without NONBLOCK, opening a pipe would wait for someone to write into it.
        let flags = flags | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        openat(&self.0, name, flags, Mode::empty()).map(File::from)
    }

    fn dir(&self, name: &str) -> io::Result<Option<Self>> {
        match self.open(name, OFlags::RDONLY | OFlags::DIRECTORY) {
            Ok(dir) => Ok(Some(Self(dir))),
            Err(Errno::NOENT) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn file(&self, name: &str) -> io::Result<Opened> {
        match self.open(name, OFlags::RDONLY) {
            Ok(file) if file.metadata()?.is_file() => Ok(Opened::File(file)),
            Ok(_) | Err(Errno::LOOP | Errno::NXIO | Errno::OPNOTSUPP) => Ok(Opened::Other),
            Err(Errno::NOENT) => Ok(Opened::Missing),
            Err(error) => Err(error.into()),
        }
    }

    /// Without those that are not text, because the engine makes no such names.
    fn names(&self) -> Result<Vec<String>, StoreError> {
        let read = |error: Errno| reading("a folder")(error.into());
        let mut names = Vec::new();
        for entry in rustix::fs::Dir::read_from(&self.0).map_err(read)? {
            if names.len() == MOST_NAMES {
                return Err(StoreError::TooMany);
            }
            match entry.map_err(read)?.file_name().to_str() {
                Ok("." | "..") | Err(_) => {}
                Ok(name) => names.push(name.to_owned()),
            }
        }
        Ok(names)
    }

    /// The size of a file, without opening it. `None` for everything else.
    fn size(&self, name: &str) -> io::Result<Option<u64>> {
        match statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(found) if FileType::from_raw_mode(found.st_mode) == FileType::RegularFile => {
                Ok(Some(u64::try_from(found.st_size).unwrap_or_default()))
            }
            Ok(_) | Err(Errno::NOENT) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn free(&self) -> io::Result<u64> {
        let disk = fstatvfs(&self.0)?;
        Ok(disk.f_bavail.saturating_mul(disk.f_frsize))
    }
}

/// What the engine writes about a message.
#[derive(Deserialize)]
struct Sheet {
    left_at: Timestamp,
    seconds: u32,
    /// Neither of the two is a reason to lose a message.
    number: Option<String>,
    device: Option<String>,
    heard: bool,
}

impl Sheet {
    fn read(text: &[u8]) -> Option<Self> {
        serde_json::from_slice(text).ok()
    }

    fn message(self, id: MessageId) -> FoundMessage {
        FoundMessage {
            id,
            left_at: self.left_at.into(),
            seconds: self.seconds,
            number: self.number.as_deref().and_then(CallerNumber::parse),
            device: self.device.and_then(|device| DeviceId::parse(&device).ok()),
            heard: self.heard,
        }
    }
}

/// Every mailbox has only one name: `7`, and not `07`.
fn mailbox_named(name: &str) -> Option<MailboxId> {
    let id = name.parse::<u32>().ok().filter(|id| *id > 0)?;
    (id.to_string() == name).then_some(MailboxId(id))
}

/// `None` if it is larger than any that the engine writes.
fn read_text(file: File) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    file.take(LARGEST_TEXT + 1).read_to_end(&mut bytes)?;
    let is_all = u64::try_from(bytes.len()).is_ok_and(|len| len <= LARGEST_TEXT);
    Ok(is_all.then_some(bytes))
}

fn scan(dir: &Path, expects_messages: bool) -> Result<Scan, StoreError> {
    let volume = reading("the volume");
    let root = Dir::root(dir).map_err(&volume)?;
    let mut scan = Scan {
        free: root.free().map_err(&volume)?,
        ..Scan::default()
    };
    let mut is_empty = true;
    for name in root.names()? {
        let Some(mailbox) = mailbox_named(&name) else {
            continue;
        };
        is_empty = false;
        // One mailbox that cannot be read says nothing about the others.
        if let Err(error) = read_mailbox(&root, mailbox, &mut scan) {
            scan.is_unreadable = true;
            let problem = format!("the mailbox {}: {error}", mailbox.0);
            scan.problems.push(problem);
            scan.found.unknown.insert(mailbox);
        }
    }
    if is_empty && expects_messages {
        return Err(StoreError::Empty);
    }
    Ok(scan)
}

fn read_mailbox(root: &Dir, mailbox: MailboxId, scan: &mut Scan) -> Result<(), StoreError> {
    let folder = root.dir(&mailbox.0.to_string());
    let Some(folder) = folder.map_err(reading("the folder"))? else {
        return Ok(());
    };
    let names = folder.names()?;
    if names.is_empty() {
        return Ok(());
    }
    let mut messages = Vec::new();
    let mut odd = 0;
    for name in names {
        let size = folder.size(&name).map_err(reading("a file"))?;
        scan.bytes = scan.bytes.saturating_add(size.unwrap_or_default());
        let id = name.strip_suffix(".json").map(MessageId::parse);
        let Some(Ok(id)) = id else {
            continue;
        };
        let text = match folder.file(&name).map_err(reading("a message"))? {
            Opened::File(file) => read_text(file).map_err(reading("a message"))?,
            // It was deleted in this moment.
            Opened::Missing => continue,
            Opened::Other => None,
        };
        match text.as_deref().and_then(Sheet::read) {
            Some(sheet) => messages.push(sheet.message(id)),
            None => {
                odd += 1;
                scan.found.unknown_messages.insert(id);
            }
        }
    }
    if odd > 0 {
        scan.problems.push(format!(
            "the mailbox {} has {odd} messages that make no sense",
            mailbox.0
        ));
    }
    scan.found.mailboxes.insert(mailbox, messages);
    Ok(())
}

fn open(dir: &Path, mailbox: MailboxId, message: MessageId) -> Result<(File, u64), StoreError> {
    let read = reading("the recording");
    let root = Dir::root(dir).map_err(&read)?;
    let folder = root.dir(&mailbox.0.to_string()).map_err(&read)?;
    let folder = folder.ok_or(StoreError::Gone)?;
    let Opened::File(file) = folder.file(&format!("{message}.wav")).map_err(&read)? else {
        return Err(StoreError::Gone);
    };
    let len = file.metadata().map_err(&read)?.len();
    if len > LARGEST_RECORDING {
        return Err(StoreError::TooLarge);
    }
    Ok((file, len))
}

#[cfg(test)]
mod tests;
