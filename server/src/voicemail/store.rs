//! The files that Asterisk keeps messages in.
//!
//! Asterisk writes them and callers have a say in what is in them, so nothing here follows a link,
//! reads more than a message can have, or trusts a name. Asterisk also moves and renumbers them at
//! any moment, so whatever changed while it was read is read again.
//!
//! A disk can hang. All of this therefore runs on threads of its own, and whoever asked is told
//! after a while.

use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{self, Read},
    os::unix::fs::{FileExt, MetadataExt},
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use rustix::{
    fs::{AtFlags, FileType, Mode, OFlags, fstatvfs, openat, statat},
    io::Errno,
};
use thiserror::Error;
use tokio::{sync::Semaphore, task::spawn_blocking, time::timeout};

use super::{Greeting, message};
use crate::{
    db::{Found, FoundMessage},
    types::{AsteriskId, Folder, MailboxId},
};

/// Asterisk writes about 400 bytes.
const LARGEST_TEXT: u64 = 4 * 1024;
/// The longest recording that Asterisk makes is a fifth of this.
const LARGEST_RECORDING: u64 = 16_000_000;
/// Far more than there can be. Asterisk stops at 100 messages in a folder.
const MOST_NAMES: usize = 10_000;

/// How often to read a mailbox that changes in the meantime, and how long to wait in between.
const LOOKS: usize = 3;
const BETWEEN_LOOKS: Duration = Duration::from_millis(100);
/// A folder that changed this recently could change again without its time saying so, because a
/// disk writes down times in steps.
const STEP_OF_TIMES: Duration = Duration::from_millis(50);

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
    #[error("the files change all the time")]
    Restless,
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
    pub greetings: HashMap<MailboxId, Greeting>,
    /// What the files take together.
    pub bytes: u64,
    /// What is free on the disk.
    pub free: u64,
    /// The disk refused to give something. A mailbox that is only busy does not count.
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

    /// Looks at everything. If messages are expected, a volume without any folders is taken for
    /// one that is not mounted.
    pub async fn scan(&self, expects_messages: bool) -> Result<Scan, StoreError> {
        let dir = self.dir.clone();
        self.scans.run(move || scan(&dir, expects_messages)).await
    }

    pub async fn open(
        &self,
        mailbox: &MailboxId,
        message: &AsteriskId,
    ) -> Result<Recording, StoreError> {
        let (dir, mailbox, message) = (self.dir.clone(), mailbox.clone(), message.clone());
        let open = self.reads.run(move || open(&dir, &mailbox, &message));
        let (file, len) = open.await?;
        Ok(Recording {
            file: Arc::new(file),
            len,
            reads: self.reads.clone(),
        })
    }
}

/// The recording of one message. It stays what it is, even if Asterisk renames or deletes it.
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
    /// A link, a folder, or something else that Asterisk does not make.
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

    /// Without those that are not text, because Asterisk makes no such names.
    fn names(&self) -> Result<Vec<String>, StoreError> {
        let read = |error: Errno| reading("a folder")(error.into());
        let mut names = Vec::new();
        for entry in rustix::fs::Dir::read_from(&self.0).map_err(read)? {
            if names.len() == MOST_NAMES {
                return Err(StoreError::TooMany);
            }
            if let Ok(name) = entry.map_err(read)?.file_name().to_str() {
                names.push(name.to_owned());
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

    /// When something was last added, renamed or removed here.
    fn changed_at(&self) -> io::Result<(i64, i64)> {
        let found = self.0.metadata()?;
        Ok((found.mtime(), found.mtime_nsec()))
    }

    fn free(&self) -> io::Result<u64> {
        let disk = fstatvfs(&self.0)?;
        Ok(disk.f_bavail.saturating_mul(disk.f_frsize))
    }

    /// Whether this name still leads to this file.
    fn still_has(&self, name: &str, file: &File) -> io::Result<bool> {
        let Opened::File(now) = self.file(name)? else {
            return Ok(false);
        };
        let (now, then) = (now.metadata()?, file.metadata()?);
        Ok((now.dev(), now.ino()) == (then.dev(), then.ino()))
    }
}

/// `msg0003`, if this is the text file of a message.
fn message_name(name: &str) -> Option<&str> {
    let name = name.strip_suffix(".txt")?;
    let position = name.strip_prefix("msg")?;
    let valid = position.len() == 4 && position.bytes().all(|b| b.is_ascii_digit());
    valid.then_some(name)
}

/// `None` if it is larger than any that Asterisk writes.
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
    let Some(boxes) = root.dir("boxes").map_err(&volume)? else {
        return if expects_messages {
            Err(StoreError::Empty)
        } else {
            Ok(scan)
        };
    };
    for name in boxes.names()? {
        let Some(mailbox) = MailboxId::parse(&name) else {
            continue;
        };
        match read_mailbox(&boxes, &name) {
            Ok(Some(contents)) => {
                scan.bytes = scan.bytes.saturating_add(contents.bytes);
                if contents.odd > 0 {
                    scan.problems.push(format!(
                        "the mailbox {mailbox} has {} files that are no messages",
                        contents.odd
                    ));
                }
                if let Some(greeting) = contents.greeting {
                    scan.greetings.insert(mailbox.clone(), greeting);
                }
                scan.found.mailboxes.insert(mailbox, contents.messages);
            }
            Ok(None) => {}
            // One mailbox that cannot be read says nothing about the others.
            Err(error) => {
                scan.is_unreadable |= !matches!(error, StoreError::Restless);
                scan.problems
                    .push(format!("the mailbox {mailbox}: {error}"));
                scan.found.unknown.insert(mailbox);
            }
        }
    }
    Ok(scan)
}

#[derive(Default)]
struct Contents {
    messages: Vec<FoundMessage>,
    greeting: Option<Greeting>,
    bytes: u64,
    /// Files with the name of a message that are none.
    odd: usize,
}

/// `None` if there is no such mailbox.
fn read_mailbox(boxes: &Dir, name: &str) -> Result<Option<Contents>, StoreError> {
    for look in 0..LOOKS {
        if look > 0 {
            thread::sleep(BETWEEN_LOOKS);
        }
        let Some(mailbox) = boxes.dir(name).map_err(reading("the folder"))? else {
            return Ok(None);
        };
        if let Some(contents) = look_into(mailbox)? {
            return Ok(Some(contents));
        }
    }
    Err(StoreError::Restless)
}

/// `None` if something changed in the meantime. A message that is moved from one folder to another
/// would then be in both or in neither.
fn look_into(mailbox: Dir) -> Result<Option<Contents>, StoreError> {
    let folder = reading("a folder");
    let mut folders = Vec::new();
    for kind in Folder::ALL {
        if let Some(dir) = mailbox.dir(kind.name()).map_err(&folder)? {
            folders.push((kind, dir));
        }
    }
    let times = || {
        let dirs = folders.iter().map(|(_, dir)| dir);
        let times = dirs.chain([&mailbox]).map(Dir::changed_at);
        times.collect::<io::Result<Vec<_>>>().map_err(&folder)
    };
    let before = times()?;
    if before.iter().any(|time| is_recent(*time)) {
        return Ok(None);
    }

    let mut contents = Contents::default();
    let mut ids = HashSet::new();
    for (kind, dir) in &folders {
        for name in dir.names()? {
            contents.count(dir, &name)?;
            if message_name(&name).is_none() {
                continue;
            }
            let text = match dir.file(&name).map_err(reading("a message"))? {
                Opened::File(file) => read_text(file).map_err(reading("a message"))?,
                Opened::Missing => return Ok(None),
                Opened::Other => None,
            };
            let Some(found) = text.and_then(|text| message::parse(&text, SystemTime::now())) else {
                contents.odd += 1;
                continue;
            };
            if ids.insert(found.id.clone()) {
                contents.messages.push(FoundMessage {
                    id: found.id,
                    folder: *kind,
                    left_at: found.left_at,
                    seconds: found.seconds,
                    number: found.number,
                    device: found.device,
                });
            }
        }
    }
    for name in mailbox.names()? {
        contents.count(&mailbox, &name)?;
    }
    let has = |name: &str| -> Result<bool, StoreError> {
        let size = mailbox.size(name).map_err(reading("a greeting"))?;
        Ok(size.is_some())
    };
    contents.greeting = if has("temp.wav")? {
        Some(Greeting::Temporary)
    } else {
        has("unavail.wav")?.then_some(Greeting::Own)
    };
    // Recordings that are being made.
    if let Some(dir) = mailbox.dir("tmp").map_err(&folder)? {
        for name in dir.names()? {
            contents.count(&dir, &name)?;
        }
    }
    Ok((times()? == before).then_some(contents))
}

impl Contents {
    fn count(&mut self, dir: &Dir, name: &str) -> Result<(), StoreError> {
        let size = dir.size(name).map_err(reading("a file"))?;
        self.bytes = self.bytes.saturating_add(size.unwrap_or_default());
        Ok(())
    }
}

fn is_recent((seconds, nanoseconds): (i64, i64)) -> bool {
    let time = (u64::try_from(seconds).ok())
        .zip(u32::try_from(nanoseconds).ok())
        .map(|(seconds, nanoseconds)| UNIX_EPOCH + Duration::new(seconds, nanoseconds));
    // A time in the future is from a clock that has been set back since, and says nothing.
    time.and_then(|time| SystemTime::now().duration_since(time).ok())
        .is_some_and(|age| age < STEP_OF_TIMES)
}

fn open(dir: &Path, mailbox: &MailboxId, message: &AsteriskId) -> Result<(File, u64), StoreError> {
    for look in 0..LOOKS {
        if look > 0 {
            thread::sleep(BETWEEN_LOOKS);
        }
        let Some(file) = find(dir, mailbox, message)? else {
            continue;
        };
        let len = file.metadata().map_err(reading("the recording"))?.len();
        if len > LARGEST_RECORDING {
            return Err(StoreError::TooLarge);
        }
        return Ok((file, len));
    }
    Err(StoreError::Gone)
}

/// The recording that belongs to this message, and not to the one that has its name now.
fn find(dir: &Path, mailbox: &MailboxId, message: &AsteriskId) -> Result<Option<File>, StoreError> {
    let read = reading("the message");
    let root = Dir::root(dir).map_err(&read)?;
    let Some(boxes) = root.dir("boxes").map_err(&read)? else {
        return Ok(None);
    };
    let Some(mailbox) = boxes.dir(mailbox.as_str()).map_err(&read)? else {
        return Ok(None);
    };
    for folder in Folder::ALL {
        let Some(folder) = mailbox.dir(folder.name()).map_err(&read)? else {
            continue;
        };
        for text_name in folder.names()? {
            let Some(name) = message_name(&text_name) else {
                continue;
            };
            let Opened::File(text) = folder.file(&text_name).map_err(&read)? else {
                continue;
            };
            let copy = text.try_clone().map_err(&read)?;
            let found = read_text(copy).map_err(&read)?;
            let found = found.and_then(|text| message::parse(&text, SystemTime::now()));
            if found.is_none_or(|found| found.id != *message) {
                continue;
            }
            let audio_name = format!("{name}.wav");
            let Opened::File(audio) = folder.file(&audio_name).map_err(&read)? else {
                return Ok(None);
            };
            // Asterisk renames the recording first and then the text. If both names still lead
            // where they did, the two belong together.
            let is_same = folder.still_has(&text_name, &text).map_err(&read)?
                && folder.still_has(&audio_name, &audio).map_err(&read)?;
            return Ok(is_same.then_some(audio));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        os::unix::{
            fs::{PermissionsExt, symlink},
            net::UnixListener,
        },
        sync::mpsc,
    };

    use tempfile::TempDir;

    use super::*;
    use crate::voicemail::sample::{Sample, files, recording};

    const MAILBOX: &str = "e5b1f0c3d2a497e68";
    const OTHER: &str = "e00112233445566aa";
    /// Must be in the past, because no message is from later than now.
    const LEFT: u64 = 1_766_570_000;

    struct Setup {
        dir: TempDir,
        store: Store,
    }

    impl Setup {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            fs::create_dir(dir.path().join("boxes")).unwrap();
            let store = Store::new(dir.path().into());
            Self { dir, store }
        }

        fn mailbox(&self, mailbox: &str) -> PathBuf {
            self.dir.path().join("boxes").join(mailbox)
        }

        fn put(&self, folder: &str, position: u32, counter: u32) -> Sample {
            let sample = Sample::new(LEFT + u64::from(counter), counter);
            let folder = self.mailbox(MAILBOX).join(folder);
            sample.put(&folder, position).unwrap();
            sample
        }

        async fn scan(&self) -> Scan {
            self.store.scan(true).await.unwrap()
        }

        /// The position of each message in the order in which they came, and where it is.
        async fn messages(&self) -> Vec<(String, Folder)> {
            let mut messages = self
                .scan()
                .await
                .found
                .mailboxes
                .remove(&id(MAILBOX))
                .unwrap();
            messages.sort_by_key(|message| message.left_at);
            let place = |message: FoundMessage| (message.id.to_string(), message.folder);
            messages.into_iter().map(place).collect()
        }

        async fn open(&self, sample: &Sample) -> Result<Recording, StoreError> {
            let message = AsteriskId::parse(&sample.msg_id()).unwrap();
            self.store.open(&id(MAILBOX), &message).await
        }
    }

    fn id(mailbox: &str) -> MailboxId {
        MailboxId::parse(mailbox).unwrap()
    }

    #[tokio::test]
    async fn everything_is_found() {
        let setup = Setup::new();
        let new = setup.put("INBOX", 0, 1);
        let urgent = setup.put("Urgent", 0, 2);
        let heard = setup.put("Old", 0, 3);
        let filed = setup.put("Family", 12, 4);
        let mailbox = setup.mailbox(MAILBOX);
        fs::write(mailbox.join("unavail.wav"), recording(1)).unwrap();
        fs::create_dir(mailbox.join("tmp")).unwrap();
        fs::write(mailbox.join("tmp/a1B2c3.wav"), [0; 1_000]).unwrap();
        fs::create_dir(setup.mailbox(OTHER)).unwrap();

        assert_eq!(
            setup.messages().await,
            [
                (new.msg_id(), Folder::Inbox),
                (urgent.msg_id(), Folder::Urgent),
                (heard.msg_id(), Folder::Old),
                (filed.msg_id(), Folder::Family),
            ]
        );
        let scan = setup.scan().await;
        assert_eq!(scan.problems, [""; 0]);
        assert!(scan.found.mailboxes[&id(OTHER)].is_empty());
        assert_eq!(scan.found.unknown, HashSet::new());
        assert_eq!(scan.greetings, [(id(MAILBOX), Greeting::Own)].into());
        let texts: usize = [&new, &urgent, &heard, &filed]
            .iter()
            .map(|sample| sample.text().len() + recording(sample.duration).len())
            .sum();
        let bytes = texts + recording(1).len() + 1_000;
        assert_eq!(scan.bytes, u64::try_from(bytes).unwrap());
        assert!(scan.free > 0);
    }

    #[tokio::test]
    async fn a_temporary_greeting_counts_before_the_other() {
        let setup = Setup::new();
        let mailbox = setup.mailbox(MAILBOX);
        fs::create_dir(&mailbox).unwrap();
        assert_eq!(setup.scan().await.greetings, HashMap::new());
        for (name, greeting) in [
            // The recorded name is no greeting.
            ("greet.wav", None),
            ("temp.wav", Some(Greeting::Temporary)),
            ("unavail.wav", Some(Greeting::Temporary)),
        ] {
            fs::write(mailbox.join(name), recording(1)).unwrap();
            assert_eq!(
                setup.scan().await.greetings.get(&id(MAILBOX)),
                greeting.as_ref()
            );
        }
        fs::remove_file(mailbox.join("temp.wav")).unwrap();
        let greetings = setup.scan().await.greetings;
        assert_eq!(greetings[&id(MAILBOX)], Greeting::Own);
    }

    /// Asterisk copies a message into the other folder before it deletes the first one.
    #[tokio::test]
    async fn a_message_in_two_folders_is_one_new_message() {
        let setup = Setup::new();
        let sample = setup.put("INBOX", 0, 1);
        sample.put(&setup.mailbox(MAILBOX).join("Old"), 7).unwrap();
        assert_eq!(setup.messages().await, [(sample.msg_id(), Folder::Inbox)]);
    }

    /// The recording comes first, and there is no message until its text is there.
    #[tokio::test]
    async fn a_recording_without_a_text_is_no_message() {
        let setup = Setup::new();
        let sample = setup.put("INBOX", 0, 1);
        let [_, text] = files(&setup.mailbox(MAILBOX).join("INBOX"), 0);
        fs::remove_file(text).unwrap();
        assert_eq!(setup.messages().await, []);
        assert!(matches!(setup.open(&sample).await, Err(StoreError::Gone)));
    }

    #[tokio::test]
    async fn a_volume_that_is_not_there_is_not_an_empty_one() {
        let setup = Setup::new();
        let missing = Store::new(setup.dir.path().join("missing"));
        for expects_messages in [false, true] {
            let found = missing.scan(expects_messages).await;
            assert!(matches!(found, Err(StoreError::Io { .. })), "{found:?}");
        }
        // Docker makes an empty folder where the volume should have been.
        fs::remove_dir(setup.dir.path().join("boxes")).unwrap();
        let found = setup.store.scan(true).await;
        assert!(matches!(found, Err(StoreError::Empty)), "{found:?}");
        // Asterisk makes the folder for the first message.
        assert!(setup.store.scan(false).await.is_ok());
    }

    #[tokio::test]
    async fn a_mailbox_that_cannot_be_read_does_not_hide_the_others() {
        let setup = Setup::new();
        setup.put("INBOX", 0, 1);
        let other = setup.mailbox(OTHER).join("INBOX");
        Sample::new(LEFT, 9).put(&other, 0).unwrap();
        fs::set_permissions(&other, fs::Permissions::from_mode(0o000)).unwrap();
        // Whoever may read everything anyway cannot try this.
        if fs::read_dir(&other).is_err() {
            let scan = setup.scan().await;
            assert_eq!(scan.found.unknown, [id(OTHER)].into());
            assert_eq!(scan.found.mailboxes.len(), 1);
            assert_eq!(scan.problems.len(), 1);
            assert!(scan.is_unreadable);
        }
        fs::set_permissions(&other, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(setup.scan().await.found.mailboxes.len(), 2);
    }

    /// Links could lead to the secrets of this service.
    #[tokio::test]
    async fn no_link_is_followed() {
        let setup = Setup::new();
        let secret = setup.dir.path().join("secret");
        let sample = Sample::new(LEFT, 1);
        sample.put(&secret, 0).unwrap();

        // A mailbox, a folder, a text, and a recording.
        symlink(&secret, setup.mailbox(OTHER)).unwrap();
        let scan = setup.scan().await;
        assert_eq!(scan.found.unknown, [id(OTHER)].into());
        fs::remove_file(setup.mailbox(OTHER)).unwrap();

        let mailbox = setup.mailbox(MAILBOX);
        fs::create_dir(&mailbox).unwrap();
        symlink(&secret, mailbox.join("INBOX")).unwrap();
        assert_eq!(setup.scan().await.found.unknown, [id(MAILBOX)].into());
        assert!(setup.open(&sample).await.is_err());
        fs::remove_file(mailbox.join("INBOX")).unwrap();

        fs::create_dir(mailbox.join("INBOX")).unwrap();
        let ([audio, text], from) = (files(&mailbox.join("INBOX"), 0), files(&secret, 0));
        symlink(&from[1], &text).unwrap();
        symlink(&from[0], &audio).unwrap();
        assert_eq!(setup.messages().await, []);
        assert_eq!(setup.scan().await.problems.len(), 1);
        assert!(matches!(setup.open(&sample).await, Err(StoreError::Gone)));
        fs::remove_file(&text).unwrap();
        fs::copy(&from[1], &text).unwrap();
        assert_eq!(setup.messages().await.len(), 1);
        assert!(matches!(setup.open(&sample).await, Err(StoreError::Gone)));

        symlink(&from[0], mailbox.join("temp.wav")).unwrap();
        assert_eq!(setup.scan().await.greetings, HashMap::new());
    }

    /// A pipe would wait for someone to write into it.
    #[tokio::test]
    async fn whatever_is_no_file_is_no_message() {
        let setup = Setup::new();
        let inbox = setup.mailbox(MAILBOX).join("INBOX");
        fs::create_dir_all(inbox.join("msg0000.txt")).unwrap();
        // The path of a socket must be short, so it is made elsewhere.
        let elsewhere = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let socket = elsewhere.path().join("s");
        let _socket = UnixListener::bind(&socket).unwrap();
        let moved = fs::rename(&socket, inbox.join("msg0001.txt"));
        let expected = if moved.is_ok() { 2 } else { 1 };
        fs::write(inbox.join("msg0002.txt"), vec![b' '; 5_000]).unwrap();
        fs::write(inbox.join("msg0003.txt"), [0xff; 100]).unwrap();
        let good = setup.put("INBOX", 4, 1);
        assert_eq!(setup.messages().await, [(good.msg_id(), Folder::Inbox)]);
        let problem = format!(
            "the mailbox {MAILBOX} has {} files that are no messages",
            expected + 2
        );
        assert_eq!(setup.scan().await.problems, [problem]);
    }

    #[tokio::test]
    async fn only_names_that_asterisk_gives_count() {
        let setup = Setup::new();
        let sample = setup.put("INBOX", 0, 1);
        let inbox = setup.mailbox(MAILBOX).join("INBOX");
        for name in [
            "msg1.txt",
            "msg00001.txt",
            "msg000a.txt",
            "MSG0001.txt",
            ".msg0001.txt",
        ] {
            fs::write(inbox.join(name), Sample::new(LEFT, 2).text()).unwrap();
        }
        // Folders and mailboxes too.
        Sample::new(LEFT, 3)
            .put(&setup.mailbox(MAILBOX).join("Inbox2"), 0)
            .unwrap();
        // This one is not `MAILBOX` with a capital, which would be the same folder on a Mac.
        for name in ["101", "E0011223344556677", "tmp"] {
            let folder = setup.mailbox(name).join("INBOX");
            Sample::new(LEFT, 4).put(&folder, 0).unwrap();
        }
        assert_eq!(setup.messages().await, [(sample.msg_id(), Folder::Inbox)]);
        let found = setup.scan().await.found;
        assert_eq!(found.mailboxes.keys().collect::<Vec<_>>(), [&id(MAILBOX)]);
    }

    #[tokio::test]
    async fn a_mailbox_that_changes_all_the_time_is_left_as_it_was() {
        let setup = Setup::new();
        setup.put("INBOX", 0, 1);
        let inbox = setup.mailbox(MAILBOX).join("INBOX");
        let (stop, stopped) = mpsc::channel::<()>();
        let busy = thread::spawn(move || {
            while stopped.recv_timeout(Duration::from_millis(5)).is_err() {
                fs::write(inbox.join("other"), "").unwrap();
                fs::remove_file(inbox.join("other")).unwrap();
            }
        });
        // Until it has started.
        thread::sleep(Duration::from_millis(50));
        let scan = setup.scan().await;
        assert_eq!(scan.found.unknown, [id(MAILBOX)].into());
        assert!(!scan.is_unreadable);
        stop.send(()).unwrap();
        busy.join().unwrap();
        assert_eq!(setup.messages().await.len(), 1);
    }

    #[tokio::test]
    async fn a_recording_is_read_in_parts() {
        let setup = Setup::new();
        let sample = setup.put("Old", 3, 1);
        let whole = recording(sample.duration);
        let opened = setup.open(&sample).await.unwrap();
        assert_eq!(opened.len(), u64::try_from(whole.len()).unwrap());
        assert_eq!(opened.read(0, 44).await.unwrap(), whole[..44]);
        assert_eq!(
            opened.read(20_000, 30_000).await.unwrap(),
            whole[20_000..50_000]
        );
        assert!(opened.read(opened.len() - 1, 2).await.is_err());
        // It is the same recording, also when the message is gone.
        fs::remove_dir_all(setup.mailbox(MAILBOX)).unwrap();
        assert_eq!(opened.read(0, 44).await.unwrap(), whole[..44]);
        assert!(matches!(setup.open(&sample).await, Err(StoreError::Gone)));
    }

    /// Asterisk closes the gap when a message is deleted: every later one gets another name.
    #[tokio::test]
    async fn a_message_is_found_by_what_it_is_and_not_by_its_name() {
        let setup = Setup::new();
        let first = setup.put("INBOX", 0, 1);
        let mut second = Sample::new(LEFT + 2, 2);
        second.duration = 4;
        let inbox = setup.mailbox(MAILBOX).join("INBOX");
        second.put(&inbox, 1).unwrap();
        let length = u64::try_from(recording(4).len()).unwrap();
        assert_eq!(setup.open(&second).await.unwrap().len(), length);

        for (from, to) in files(&inbox, 1).iter().zip(files(&inbox, 0)) {
            fs::rename(from, to).unwrap();
        }
        assert_eq!(setup.open(&second).await.unwrap().len(), length);
        assert!(matches!(setup.open(&first).await, Err(StoreError::Gone)));
    }

    /// While messages are renumbered, nobody may ever hear another one than they asked for.
    #[tokio::test]
    async fn renumbering_never_leads_to_another_message() {
        let setup = Setup::new();
        let inbox = setup.mailbox(MAILBOX).join("INBOX");
        let mut samples = Vec::new();
        for counter in 0..4 {
            let mut sample = Sample::new(LEFT + u64::from(counter), counter);
            sample.duration = counter + 1;
            sample.put(&inbox, counter).unwrap();
            samples.push(sample);
        }
        let (stop, stopped) = mpsc::channel::<()>();
        let busy = thread::spawn(move || {
            while stopped.try_recv().is_err() {
                // All move up by one place, the recording before the text, and then back.
                for (from, to) in [
                    (3, 4),
                    (2, 3),
                    (1, 2),
                    (0, 1),
                    (1, 0),
                    (2, 1),
                    (3, 2),
                    (4, 3),
                ] {
                    for (from, to) in files(&inbox, from).iter().zip(files(&inbox, to)) {
                        fs::rename(from, to).unwrap();
                        thread::sleep(Duration::from_micros(100));
                    }
                }
            }
        });
        let mut opened = 0;
        for sample in samples.iter().cycle().take(40) {
            if let Ok(found) = setup.open(sample).await {
                let length = recording(sample.duration).len();
                assert_eq!(found.len(), u64::try_from(length).unwrap());
                opened += 1;
            }
        }
        stop.send(()).unwrap();
        busy.join().unwrap();
        assert!(opened > 0);
    }

    #[tokio::test]
    async fn a_recording_that_is_far_too_large_is_refused() {
        let setup = Setup::new();
        let sample = setup.put("INBOX", 0, 1);
        let [audio, _] = files(&setup.mailbox(MAILBOX).join("INBOX"), 0);
        // Takes no space: nothing is written.
        let file = fs::File::create(audio).unwrap();
        file.set_len(LARGEST_RECORDING + 1).unwrap();
        assert!(matches!(
            setup.open(&sample).await,
            Err(StoreError::TooLarge)
        ));
    }

    /// A network drive that is gone can keep whoever reads from it waiting for ever.
    #[tokio::test]
    async fn a_disk_that_hangs_takes_only_so_many_threads() {
        let disk = Disk::new(2, Duration::from_millis(50));
        let (release, hang) = mpsc::channel::<()>();
        let hang = Arc::new(std::sync::Mutex::new(hang));
        let started = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        for _ in 0..5 {
            let (hang, started) = (hang.clone(), started.clone());
            let result = disk.run(move || {
                started.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let _ = hang.lock().unwrap().recv();
                Ok(())
            });
            assert!(matches!(result.await, Err(StoreError::Slow)));
        }
        assert_eq!(started.load(std::sync::atomic::Ordering::Relaxed), 2);
        // It is back.
        drop(release);
        let mut result = Err(StoreError::Slow);
        for _ in 0..100 {
            if result.is_ok() {
                break;
            }
            result = disk.run(|| Ok(())).await;
        }
        assert!(result.is_ok());
    }
}
