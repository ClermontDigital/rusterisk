use std::{
    collections::HashSet,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::SystemTime,
};

use tempfile::TempDir;

use super::*;
use crate::voicemail::office::{Sample, extension_id, message_id, recording};

const LEFT: u64 = 1_766_570_000;

struct Setup {
    dir: TempDir,
    store: Store,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let volume = dir.path().join("volume");
        fs::create_dir(&volume).unwrap();
        let store = Store::new(volume);
        Self { dir, store }
    }

    fn mailbox(&self, extension: ExtensionId) -> PathBuf {
        self.dir.path().join("volume").join(extension.to_string())
    }

    fn put(&self, n: u32) -> Sample {
        let sample = Sample::new(LEFT + u64::from(n), n);
        sample.put(&self.mailbox(ours()));
        sample
    }

    async fn scan(&self) -> Scan {
        self.store.scan(true).await.unwrap()
    }

    async fn messages(&self) -> Vec<MessageId> {
        let found = self.scan().await.found.mailboxes.remove(&ours());
        let mut ids: Vec<_> = found.unwrap().into_iter().map(|m| m.id).collect();
        ids.sort();
        ids
    }

    async fn open(&self, sample: &Sample) -> Result<Recording, StoreError> {
        self.store.open(ours(), sample.id).await
    }
}

fn ours() -> ExtensionId {
    extension_id(7)
}

fn other() -> ExtensionId {
    extension_id(8)
}

fn len(bytes: usize) -> u64 {
    u64::try_from(bytes).unwrap()
}

#[tokio::test]
async fn everything_is_found() {
    let setup = Setup::new();
    let caller = crate::types::new_device_id();
    let new = Sample {
        device: Some(caller.clone()),
        ..Sample::new(LEFT + 1, 1)
    };
    let heard = Sample {
        heard: true,
        number: None,
        seconds: 4,
        ..Sample::new(LEFT + 2, 2)
    };
    for sample in [&new, &heard] {
        sample.put(&setup.mailbox(ours()));
    }
    fs::write(setup.mailbox(ours()).join("greeting.wav"), recording(1)).unwrap();
    // Someone has begun to leave one more.
    fs::write(
        setup.mailbox(ours()).join(format!("{}.wav", message_id(3))),
        recording(1),
    )
    .unwrap();
    // The folder of a mailbox stays when its last message goes.
    fs::create_dir(setup.mailbox(other())).unwrap();

    let mut scan = setup.scan().await;
    let mut messages = scan.found.mailboxes.remove(&ours()).unwrap();
    messages.sort_by_key(|message| message.left_at);
    let left_at = |n| SystemTime::UNIX_EPOCH + Duration::from_secs(LEFT + n);
    assert_eq!(
        messages,
        [
            FoundMessage {
                id: message_id(1),
                left_at: left_at(1),
                seconds: 2,
                number: CallerNumber::parse("0299990000"),
                device: Some(caller),
                heard: false,
            },
            FoundMessage {
                id: message_id(2),
                left_at: left_at(2),
                seconds: 4,
                number: None,
                device: None,
                heard: true,
            },
        ]
    );
    assert_eq!(scan.problems, [""; 0]);
    assert!(scan.found.mailboxes.is_empty(), "an empty one has no files");
    assert!(scan.found.unknown.is_empty() && !scan.is_unreadable);
    let bytes = new.text().len() + heard.text().len();
    let sounds = [2, 4, 1, 1].map(|seconds| recording(seconds).len());
    assert_eq!(scan.bytes, len(bytes + sounds.iter().sum::<usize>()));
    assert!(scan.free > 0);
}

/// Callers have a say in it, and a volume can come from a backup.
#[tokio::test]
async fn a_sheet_can_hold_anything() {
    let setup = Setup::new();
    let sample = setup.put(1);
    let path = setup.mailbox(ours()).join(format!("{}.json", sample.id));
    let put = |text: &str| fs::write(&path, text).unwrap();
    // The message stays, without what makes no sense.
    for number in ["\"x\\n[evil]\"", "\"\"", "\"0412 345 678\"", "null"] {
        put(&format!(
            "{{\"left_at\":\"2026-01-31T09:30:00Z\",\"seconds\":4,\"number\":{number},\
             \"device\":\"../../x\",\"heard\":false,\"more\":[1]}}"
        ));
        let scan = setup.scan().await;
        let message = &scan.found.mailboxes[&ours()][0];
        assert_eq!((&message.number, &message.device), (&None, &None));
        assert_eq!(message.seconds, 4);
        assert!(scan.found.unknown_messages.is_empty());
    }
    // It is there, but nobody knows what it is.
    let long = format!("{}{}", sample.text(), " ".repeat(5_000));
    for text in ["", "{}", "[]", "\u{0}", "{\"left_at\":\"tomorrow\"}", &long] {
        put(text);
        let scan = setup.scan().await;
        assert!(scan.found.mailboxes[&ours()].is_empty(), "{text:.40}");
        assert_eq!(scan.found.unknown_messages, HashSet::from([sample.id]));
        let problem = format!("the mailbox {} has 1 messages that make no sense", ours());
        assert_eq!(scan.problems, [problem]);
        assert!(!scan.is_unreadable, "it is no trouble with the disk");
    }
}

#[tokio::test]
async fn a_recording_without_a_text_is_no_message() {
    let setup = Setup::new();
    let sample = setup.put(1);
    let text = setup.mailbox(ours()).join(format!("{}.json", sample.id));
    fs::remove_file(text).unwrap();
    assert_eq!(setup.messages().await, []);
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
    let found = setup.store.scan(true).await;
    assert!(matches!(found, Err(StoreError::Empty)), "{found:?}");
    assert!(setup.store.scan(false).await.is_ok());
    // The folder of a mailbox stays when its last message goes.
    fs::create_dir(setup.mailbox(other())).unwrap();
    assert!(setup.store.scan(true).await.is_ok());
}

#[tokio::test]
async fn a_mailbox_that_cannot_be_read_does_not_hide_the_others() {
    let setup = Setup::new();
    let sample = setup.put(1);
    let folder = setup.mailbox(other());
    Sample::new(LEFT, 9).put(&folder);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o000)).unwrap();
    // Whoever may read everything anyway cannot try this.
    if fs::read_dir(&folder).is_err() {
        assert_eq!(setup.messages().await, [sample.id]);
        let scan = setup.scan().await;
        assert_eq!(scan.found.unknown, HashSet::from([other()]));
        assert_eq!(scan.problems.len(), 1);
        assert!(scan.is_unreadable);
    }
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(setup.scan().await.found.mailboxes.len(), 2);
}

/// Whoever can write there could have this service read names without end.
#[tokio::test]
async fn a_mailbox_with_far_too_many_files_is_not_read() {
    let setup = Setup::new();
    let sample = setup.put(1);
    let folder = setup.mailbox(other());
    fs::create_dir(&folder).unwrap();
    for n in 0..=MOST_NAMES {
        fs::write(folder.join(n.to_string()), "").unwrap();
    }
    let scan = setup.scan().await;
    assert_eq!(scan.found.unknown, HashSet::from([other()]));
    assert!(scan.is_unreadable);
    let problem = format!("the mailbox {}: there are too many files", other());
    assert_eq!(scan.problems, [problem]);
    assert_eq!(setup.messages().await, [sample.id]);
}

/// Links could lead to the secrets of this service.
#[tokio::test]
async fn no_link_is_followed() {
    let setup = Setup::new();
    let secret = setup.dir.path().join("secret");
    let sample = Sample::new(LEFT, 1);
    sample.put(&secret);

    // First a whole mailbox.
    symlink(&secret, setup.mailbox(ours())).unwrap();
    let scan = setup.scan().await;
    assert_eq!(scan.found.unknown, HashSet::from([ours()]));
    assert!(setup.open(&sample).await.is_err());
    fs::remove_file(setup.mailbox(ours())).unwrap();

    // Then its files.
    fs::create_dir(setup.mailbox(ours())).unwrap();
    let names = ["json", "wav"].map(|kind| format!("{}.{kind}", sample.id));
    for name in &names {
        symlink(secret.join(name), setup.mailbox(ours()).join(name)).unwrap();
    }
    let scan = setup.scan().await;
    assert!(scan.found.mailboxes[&ours()].is_empty());
    assert_eq!(scan.found.unknown_messages, HashSet::from([sample.id]));
    assert_eq!(scan.bytes, 0);
    let opened = setup.open(&sample).await;
    assert!(matches!(opened, Err(StoreError::Gone)), "a link is no file");
}

/// Opening a pipe would wait for someone to write into it.
#[tokio::test]
async fn whatever_is_no_file_is_no_message() {
    let setup = Setup::new();
    let good = setup.put(1);
    let mailbox = setup.mailbox(ours());
    fs::create_dir(mailbox.join(format!("{}.json", message_id(2)))).unwrap();
    let pipe = Sample::new(LEFT, 3);
    for kind in ["json", "wav"] {
        let path = mailbox.join(format!("{}.{kind}", pipe.id));
        let made = Command::new("mkfifo").arg(path).status().unwrap();
        assert!(made.success());
    }
    assert_eq!(setup.messages().await, [good.id]);
    let scan = setup.scan().await;
    let expected = HashSet::from([message_id(2), pipe.id]);
    assert_eq!(scan.found.unknown_messages, expected);
    assert!(matches!(setup.open(&pipe).await, Err(StoreError::Gone)));
}

#[tokio::test]
async fn only_names_that_the_engine_gives_count() {
    let setup = Setup::new();
    let sample = setup.put(1);
    let mailbox = setup.mailbox(ours());
    let long = format!("{}0.json", message_id(2));
    let upper = format!("{}.json", "A".repeat(32));
    for name in ["1.json", ".json", "new", &long, &upper, "x.json"] {
        fs::write(mailbox.join(name), sample.text()).unwrap();
    }
    let id = other().to_string();
    let names = [&id[1..], &format!("0{id}"), &format!("+{}", &id[1..]), "8"];
    for name in names.into_iter().chain([&*"A".repeat(32), "lost+found"]) {
        let folder = setup.dir.path().join("volume").join(name);
        Sample::new(LEFT, 4).put(&folder);
    }
    assert_eq!(setup.messages().await, [sample.id]);
    let scan = setup.scan().await;
    assert_eq!(scan.found.mailboxes.len(), 1);
    assert!(scan.found.unknown_messages.is_empty());
    // Without the real one, this is not the volume of the engine.
    fs::remove_dir_all(mailbox).unwrap();
    let found = setup.store.scan(true).await;
    assert!(matches!(found, Err(StoreError::Empty)), "{found:?}");
}

#[tokio::test]
async fn a_recording_is_read_in_parts() {
    let setup = Setup::new();
    let sample = setup.put(1);
    let whole = recording(sample.seconds);
    let opened = setup.open(&sample).await.unwrap();
    assert_eq!(opened.len(), len(whole.len()));
    assert_eq!(opened.read(0, 44).await.unwrap(), whole[..44]);
    let part = opened.read(20_000, 10_000).await.unwrap();
    assert_eq!(part, whole[20_000..30_000]);
    assert!(opened.read(opened.len() - 1, 2).await.is_err());
    // It is the same recording, also when the message is gone.
    fs::remove_dir_all(setup.mailbox(ours())).unwrap();
    assert_eq!(opened.read(0, 44).await.unwrap(), whole[..44]);
    assert!(matches!(setup.open(&sample).await, Err(StoreError::Gone)));
}

#[tokio::test]
async fn a_recording_that_is_far_too_large_is_refused() {
    let setup = Setup::new();
    let sample = setup.put(1);
    let sound = setup.mailbox(ours()).join(format!("{}.wav", sample.id));
    // Takes no space: nothing is written.
    let file = fs::File::create(sound).unwrap();
    file.set_len(LARGEST_RECORDING).unwrap();
    assert!(setup.open(&sample).await.is_ok());
    file.set_len(LARGEST_RECORDING + 1).unwrap();
    let opened = setup.open(&sample).await;
    assert!(matches!(opened, Err(StoreError::TooLarge)));
}

/// A network drive that is gone can keep whoever reads from it waiting for ever.
#[tokio::test]
async fn a_disk_that_hangs_takes_only_so_many_threads() {
    let disk = Disk::new(2, Duration::from_millis(50));
    let (release, hang) = mpsc::channel::<()>();
    let hang = Arc::new(Mutex::new(hang));
    let started = Arc::new(AtomicUsize::new(0));
    for _ in 0..5 {
        let (hang, started) = (hang.clone(), started.clone());
        let result = disk.run(move || {
            started.fetch_add(1, Ordering::Relaxed);
            let _ = hang.lock().unwrap().recv();
            Ok(())
        });
        assert!(matches!(result.await, Err(StoreError::Slow)));
    }
    assert_eq!(started.load(Ordering::Relaxed), 2);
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
