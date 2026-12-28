use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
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

/// An engine that says what it is told to say, does nothing, and keeps what it was asked.
struct Idle {
    answer: Result<(), NotDone>,
    asked: Mutex<Vec<Task>>,
}

impl Idle {
    fn says(answer: Result<(), NotDone>) -> Arc<Self> {
        let asked = Mutex::default();
        Arc::new(Self { answer, asked })
    }

    fn asked(&self) -> usize {
        lock(&self.asked).len()
    }
}

impl CarryOut for Idle {
    fn carry_out(&self, task: Task) -> BoxFuture<'_, Result<(), NotDone>> {
        lock(&self.asked).push(task);
        Box::pin(async { self.answer.clone() })
    }
}

impl Office {
    /// A keeper that nobody has started.
    fn keeper(&self, engine: Arc<dyn CarryOut>, timing: VoicemailTiming) -> Keeper {
        Keeper {
            voicemail: self.voicemail.clone(),
            db: self.db.clone(),
            engine,
            mail: self.mail.clone(),
            timing,
        }
    }

    /// With so many messages that are known, and that somebody wants deleted. Nobody has been
    /// told to look.
    async fn with_wishes(&self, count: u32) -> ExtensionId {
        let (extension, _) = self.add("101").await;
        for n in 1..=count {
            self.leave(extension, &Sample::new(ago(600) + u64::from(n), n));
        }
        let keeper = self.keeper(Arc::new(Older), office::FAST);
        let looked = keeper.look(&mut Memory::default()).await;
        assert_eq!(looked.unwrap(), Again::Sometime);
        for n in 1..=count {
            let (by, id) = (Caller::admin(), message_id(n));
            let wanted = self.db.want(&by, Owner::Everyone, &id, Wanted::Delete);
            wanted.await.unwrap();
        }
        extension
    }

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
    // After five tries it is asked for again when the next look is due, or when somebody wants
    // something. Here somebody does, however many tries there were until now.
    office.voicemail.look_soon();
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

/// The engine may well reach the files when this service cannot read them.
#[tokio::test]
async fn what_is_wanted_is_asked_for_while_the_files_cannot_be_read() {
    let office = Office::new().await;
    office.with_wishes(2).await;
    let volume = office.dir.path().join("voicemail");
    fs::rename(&volume, office.dir.path().join("away")).unwrap();
    let engine = Idle::says(Ok(()));
    let keeper = office.keeper(engine.clone(), office::FAST);
    let looked = keeper.look(&mut Memory::default()).await;
    assert_eq!(looked.unwrap(), Again::Soon);
    assert_eq!(office.voicemail.health().state, VoicemailState::Unreadable);
    assert_eq!(engine.asked(), 2);
}

/// What it cannot do for one message it cannot do for the next.
#[tokio::test]
async fn an_engine_that_is_away_is_asked_once() {
    let office = Office::new().await;
    office.with_wishes(2).await;
    let engine = Idle::says(Err(NotDone::Unreachable));
    let keeper = office.keeper(engine.clone(), office::FAST);
    let looked = keeper.look(&mut Memory::default()).await;
    assert_eq!(looked.unwrap(), Again::Later);
    assert_eq!(engine.asked(), 1);
}

/// What has to wait for the engine's settings holds up nothing else.
#[tokio::test]
async fn what_has_to_wait_is_passed_over() {
    let office = Office::new().await;
    office.with_wishes(2).await;
    let engine = Idle::says(Err(NotDone::Waits));
    let keeper = office.keeper(engine.clone(), office::FAST);
    let looked = keeper.look(&mut Memory::default()).await;
    assert_eq!(looked.unwrap(), Again::Later);
    assert_eq!(engine.asked(), 2);
}

/// However much is wanted, the files are looked at again in between.
#[tokio::test]
async fn only_so_much_is_done_before_the_next_look() {
    let office = Office::new().await;
    office.with_wishes(TASKS_AT_ONCE as u32 + 1).await;
    let engine = Idle::says(Ok(()));
    let keeper = office.keeper(engine.clone(), office::FAST);
    let looked = keeper.look(&mut Memory::default()).await;
    assert_eq!(looked.unwrap(), Again::Soon);
    assert_eq!(engine.asked(), TASKS_AT_ONCE);
}

/// An engine that says yes and does nothing must not keep this service busy.
#[tokio::test]
async fn what_does_not_get_done_is_left_for_later() {
    let office = Office::new().await;
    office.with_wishes(1).await;
    let engine = Idle::says(Ok(()));
    let timing = VoicemailTiming {
        try_again: Duration::from_secs(60),
        ..office::FAST
    };
    let running = tokio::spawn(office.keeper(engine.clone(), timing).run());
    until(|| async { (engine.asked() >= LOOKS_AT_ONCE).then_some(()) }).await;
    sleep(Duration::from_millis(100)).await;
    assert_eq!(engine.asked(), LOOKS_AT_ONCE);
    running.abort();
}

/// Such as something in the folder that the engine cannot erase, and never will.
#[tokio::test]
async fn what_fails_again_and_again_is_asked_for_less_often() {
    let office = Office::new().await;
    office.with_wishes(1).await;
    let engine = Idle::says(Err(NotDone::Failed("something is in the way".into())));
    let keeper = office.keeper(engine.clone(), office::FAST);
    let mut memory = Memory::default();
    for _ in 1..GIVES_UP_AFTER {
        assert_eq!(keeper.look(&mut memory).await.unwrap(), Again::Later);
    }
    assert_eq!(keeper.look(&mut memory).await.unwrap(), Again::Sometime);
    assert_eq!(engine.asked(), GIVES_UP_AFTER as usize);
    // A look that finds the engine away says nothing about what cannot be done.
    let away = office.keeper(Idle::says(Err(NotDone::Unreachable)), office::FAST);
    assert_eq!(away.look(&mut memory).await.unwrap(), Again::Later);
    assert_eq!(keeper.look(&mut memory).await.unwrap(), Again::Sometime);
    // Once something gets done, it counts from the beginning.
    let keeper = office.keeper(Idle::says(Ok(())), office::FAST);
    assert_eq!(keeper.look(&mut memory).await.unwrap(), Again::Soon);
    let keeper = office.keeper(engine, office::FAST);
    assert_eq!(keeper.look(&mut memory).await.unwrap(), Again::Later);
}

/// What could not be done can also go away by itself. Then nothing is left to count.
#[tokio::test]
async fn a_look_with_nothing_to_do_forgets_what_failed() {
    let office = Office::new().await;
    let keeper = office.keeper(Idle::says(Ok(())), office::FAST);
    let mut memory = Memory {
        failed: GIVES_UP_AFTER,
        ..Memory::default()
    };
    keeper.look(&mut memory).await.unwrap();
    assert_eq!(memory.failed, 0);
}

/// Until it has looked, it does not say that all is well.
#[tokio::test]
async fn nothing_is_known_before_the_first_look() {
    let office = Office::new().await;
    let state = VoicemailState::Unreadable;
    assert_eq!(office.voicemail.health(), Health { state, bytes: 0 });
}

/// What is said about all messages is not better than what is known about each mailbox.
#[tokio::test]
async fn one_mailbox_that_cannot_be_read_shows_in_the_state() {
    let office = Office::new().await;
    let (extension, _) = office.add("101").await;
    office.leave(extension, &Sample::new(ago(60), 1));
    office.keep();
    office.until_state(VoicemailState::Ready).await;
    // A link is not followed, wherever it leads.
    let (other, _) = office.add("102").await;
    symlink(office.dir.path(), office.folder(other)).unwrap();
    office.voicemail.look_soon();
    office.until_state(VoicemailState::Unreadable).await;
    assert_eq!(office.messages("101").await.len(), 1);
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
    let bytes = office.voicemail.health().bytes;
    assert!(bytes > 0);
    let away = office.dir.path().join("away");
    fs::rename(&volume, &away).unwrap();
    for is_empty in [false, true] {
        if is_empty {
            fs::create_dir(&volume).unwrap();
        }
        office.voicemail.look_soon();
        office.until_state(VoicemailState::Unreadable).await;
        assert_eq!(office.messages("101").await.len(), 1);
        // What they took is not known to be less.
        assert_eq!(office.voicemail.health().bytes, bytes);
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
