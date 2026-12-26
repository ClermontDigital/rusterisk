use std::{
    fs,
    os::unix::fs::PermissionsExt,
    sync::atomic::{AtomicUsize, Ordering},
};

use super::*;
use crate::{
    db::{Caller, Owner, Patience, Wanted},
    test_log,
    types::{ExtensionId, MessageId},
    voicemail::office::{
        self, Office, Sample, ago, lock, message_id, number, recording, rules, until,
    },
};

struct Older;

impl CarryOut for Older {
    fn carry_out(&self, _: Task) -> BoxFuture<'_, Result<(), NotDone>> {
        Box::pin(async { Err(NotDone::Impossible) })
    }
}

impl Office {
    async fn until_there_are(&self, extension: &str, count: usize) {
        until(|| async {
            let found = self.messages(extension).await.len();
            (found == count).then_some(())
        })
        .await;
    }

    async fn until_state(&self, state: VoicemailState) {
        until(|| async { (self.voicemail.health().state == state).then_some(()) }).await;
    }

    /// What the API does.
    async fn want(&self, id: MessageId, wanted: Wanted) {
        self.db
            .want(&Caller::admin(), Owner::Everyone, &id, wanted)
            .await
            .unwrap();
        self.voicemail.look_soon();
    }

    async fn until_nothing_is_wanted(&self) {
        until(|| async { self.db.tasks().await.unwrap().is_empty().then_some(()) }).await;
    }

    /// The files of a mailbox.
    fn names(&self, extension: ExtensionId) -> Vec<String> {
        let entries = fs::read_dir(self.folder(extension)).into_iter().flatten();
        let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    }
}

fn files(n: u32) -> [String; 2] {
    ["json", "wav"].map(|kind| format!("{}.{kind}", message_id(n)))
}

#[tokio::test]
async fn a_new_message_shows_up() {
    let office = Office::new().await;
    let (extension, _) = office.add("101").await;
    let sample = Sample::new(ago(60), 1);
    office.leave(extension, &sample);
    office.keep();
    // The first look needs no hint.
    office.until_there_are("101", 1).await;
    office.until_state(VoicemailState::Ready).await;
    let bytes = recording(sample.seconds).len() + sample.text().len();
    let health = office.voicemail.health();
    assert_eq!(health.bytes, u64::try_from(bytes).unwrap());

    office.leave(extension, &Sample::new(ago(30), 2));
    office.voicemail.look_soon();
    office.until_there_are("101", 2).await;
    assert_eq!(office.record().await[0], "create_extension");
}

#[tokio::test]
async fn what_someone_wants_is_done_by_the_engine() {
    let office = Office::new().await;
    let (extension, _) = office.add("101").await;
    for n in 1..=3 {
        office.leave(extension, &Sample::new(ago(60) + u64::from(n), n));
    }
    office.keep();
    office.until_there_are("101", 3).await;
    office.want(message_id(1), Wanted::Delete).await;
    office.want(message_id(2), Wanted::Heard).await;
    office.until_nothing_is_wanted().await;
    assert_eq!(office.names(extension), [files(2), files(3)].concat());
    let now = office.messages("101").await;
    let heard: Vec<_> = now.iter().map(|m| (m.id, m.heard)).collect();
    assert_eq!(heard, [(message_id(3), false), (message_id(2), true)]);
}

/// Only the engine can say who took it away, and it does not. So nobody is blamed in the record.
#[tokio::test]
async fn the_log_says_when_a_message_is_gone_that_nobody_has_deleted() {
    let (logged, _guard) = test_log::capture(tracing::Level::WARN);
    let office = Office::new().await;
    let (extension, _) = office.add("101").await;
    office.leave(extension, &Sample::new(ago(60), 1));
    office.keep();
    office.until_there_are("101", 1).await;
    assert!(!logged.text().contains("nobody has asked for that"));
    let before = office.record().await;
    office::delete(&office.folder(extension), message_id(1));
    office.voicemail.look_soon();
    office.until_there_are("101", 0).await;
    until(|| async {
        let is_said = logged.text().contains("nobody has asked for that");
        is_said.then_some(())
    })
    .await;
    assert_eq!(office.record().await, before);
}

#[tokio::test]
async fn what_is_wanted_is_done_when_the_engine_is_back() {
    let office = Office::new().await;
    let (extension, _) = office.add("101").await;
    office.leave(extension, &Sample::new(ago(60), 1));
    office.hands.is_away.store(true, Ordering::Relaxed);
    office.keep();
    office.until_there_are("101", 1).await;
    office.want(message_id(1), Wanted::Delete).await;
    sleep(Duration::from_millis(100)).await;
    assert_eq!(office.names(extension), files(1));
    // For whoever deleted it, it is gone.
    assert!(office.messages("101").await.is_empty());
    office.hands.is_away.store(false, Ordering::Relaxed);
    office.until_nothing_is_wanted().await;
    assert!(office.names(extension).is_empty());
}

/// A mailbox whose files cannot be deleted holds up nothing else, and is never forgotten.
#[tokio::test]
async fn a_mailbox_that_cannot_be_erased_is_tried_until_it_is() {
    let office = Office::new().await;
    let (old, _) = office.add("101").await;
    let (other, _) = office.add("102").await;
    for (extension, n) in [(old, 1), (other, 2)] {
        office.leave(extension, &Sample::new(ago(60), n));
    }
    office.hands.keeps_mailboxes.store(true, Ordering::Relaxed);
    office.keep();
    office.until_there_are("101", 1).await;
    office.until_there_are("102", 1).await;
    let by = Caller::admin();
    office
        .db
        .delete_extension(&by, &number("101"))
        .await
        .unwrap();
    office.want(message_id(2), Wanted::Delete).await;
    until(|| async { office.names(other).is_empty().then_some(()) }).await;
    sleep(Duration::from_millis(100)).await;
    assert_eq!(office.db.tasks().await.unwrap(), [Task::Erase(old)]);
    assert_eq!(office.names(old), files(1));

    office.hands.keeps_mailboxes.store(false, Ordering::Relaxed);
    office.until_nothing_is_wanted().await;
    assert!(!office.folder(old).exists());
    assert!(lock(&office.hands.done).contains(&Task::Erase(old)));
}

/// An engine from before it took messages knows no orders about them.
#[tokio::test]
async fn nothing_is_done_and_nothing_is_forgotten_without_an_order() {
    let office = Office::new().await;
    let (extension, _) = office.add("101").await;
    office.leave(extension, &Sample::new(ago(60), 1));
    let keeper = Keeper {
        voicemail: office.voicemail.clone(),
        db: office.db.clone(),
        engine: Arc::new(Older),
        mail: office.mail.clone(),
        timing: office::FAST,
    };
    let mut memory = Memory::default();
    assert_eq!(keeper.look(&mut memory).await.unwrap(), Again::Sometime);
    office.want(message_id(1), Wanted::Delete).await;
    for _ in 0..3 {
        assert_eq!(keeper.look(&mut memory).await.unwrap(), Again::Later);
    }
    let wanted = [Task::Delete(extension, message_id(1))];
    assert_eq!(office.db.tasks().await.unwrap(), wanted);
    assert_eq!(office.names(extension), files(1));
}

#[tokio::test]
async fn nobody_can_read_the_folder() {
    let office = Office::new().await;
    let (extension, _) = office.add("101").await;
    office.leave(extension, &Sample::new(ago(60), 1));
    office.keep();
    office.until_there_are("101", 1).await;
    let volume = office.dir.path().join("voicemail");
    fs::set_permissions(&volume, fs::Permissions::from_mode(0o000)).unwrap();
    // Whoever may read everything anyway cannot try this.
    if fs::read_dir(&volume).is_err() {
        office.voicemail.look_soon();
        office.until_state(VoicemailState::Unreadable).await;
        // It is not known that they are gone.
        assert_eq!(office.messages("101").await.len(), 1);
    }
    fs::set_permissions(&volume, fs::Permissions::from_mode(0o755)).unwrap();
    office.voicemail.look_soon();
    office.until_state(VoicemailState::Ready).await;

    // The volume is not mounted, or an empty one is there instead.
    let away = office.dir.path().join("away");
    fs::rename(&volume, &away).unwrap();
    for is_empty in [false, true] {
        if is_empty {
            fs::create_dir(&volume).unwrap();
        }
        office.voicemail.look_soon();
        office.until_state(VoicemailState::Unreadable).await;
        assert_eq!(office.messages("101").await.len(), 1);
    }
    fs::remove_dir(&volume).unwrap();
    fs::rename(&away, &volume).unwrap();
    office.voicemail.look_soon();
    office.until_state(VoicemailState::Ready).await;
    assert_eq!(office.messages("101").await.len(), 1);
}

#[tokio::test]
async fn the_messages_take_all_the_space_they_may() {
    let office = Office::with(VoicemailRules {
        space: 50_000,
        ..rules()
    })
    .await;
    let (extension, _) = office.add("101").await;
    office.leave(extension, &Sample::new(ago(60), 1));
    office.keep();
    office.until_state(VoicemailState::Ready).await;
    office.leave(extension, &Sample::new(ago(50), 2));
    office.voicemail.look_soon();
    office.until_state(VoicemailState::Full).await;
    office.until_there_are("101", 2).await;
    for message in office.messages("101").await {
        office.want(message.id, Wanted::Delete).await;
    }
    office.until_state(VoicemailState::Ready).await;
}

#[tokio::test]
async fn a_disk_that_is_nearly_full_is_reported() {
    let office = Office::with(VoicemailRules {
        free_to_record: u64::MAX,
        ..rules()
    })
    .await;
    office.keep();
    office.until_state(VoicemailState::Full).await;
}

#[tokio::test]
async fn the_mailer_is_told_of_messages_for_it() {
    let office = Office::new().await;
    let (extension, _) = office.add("101").await;
    let to = "sam@office.example";
    office.mail_to("101", to, Default::default()).await;
    office.keep();
    office.leave(extension, &Sample::new(ago(60), 1));
    office.voicemail.look_soon();
    let told = tokio::time::timeout(Duration::from_secs(20), office.mail.notified());
    told.await.unwrap();
    let patience = Patience {
        tries: 1,
        timeouts: 1,
        longest_wait: Duration::from_secs(60),
    };
    let due = office.db.due_mails(SystemTime::now(), patience).await;
    assert_eq!(due.unwrap().len(), 1);
}

/// A mistake in here must not stop the service, and must not be the end of voicemail either.
#[tokio::test]
async fn a_part_that_ends_starts_again() {
    let starts = Arc::new(AtomicUsize::new(0));
    let count = starts.clone();
    let running = tokio::spawn(keep_running("test", Duration::from_millis(1), move || {
        let count = count.clone();
        async move {
            match count.fetch_add(1, Ordering::Relaxed) {
                0 => panic!("this is part of the test"),
                1 => {}
                _ => std::future::pending().await,
            }
        }
    }));
    until(|| async { (starts.load(Ordering::Relaxed) == 3).then_some(()) }).await;
    running.abort();
}
