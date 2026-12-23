//! Keeps the database in line with the messages on the disk, and has Asterisk do what someone
//! wants done with them.
//!
//! It looks at everything now and then, so it does not matter if it misses something. Nothing
//! depends on it: when it cannot go on, messages are still taken and can be heard with `*97`.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime},
};

use tokio::{
    sync::{self, Notify, mpsc, watch},
    task::JoinSet,
    time::sleep,
};
use tracing::{error, info, warn};

use super::{
    Facts, Greeting, Recording, Scan, Store, StoreError, VoicemailRules, callers::Callers,
};
use crate::{
    ami::{Changed, Control, ControlError, MailboxChanged, MailboxReason, MessageChange, Status},
    apply::Applier,
    complaints::Complaints,
    db::{Db, DbError, Found, MessagePlace, Wanted, WantedChange},
    types::{Folder, MailboxId},
};

#[derive(Debug, Clone)]
pub struct VoicemailTiming {
    pub look_every: Duration,
    /// The shortest time from one look to the next. Many callers at once cause many hints.
    pub pause: Duration,
}

impl Default for VoicemailTiming {
    fn default() -> Self {
        Self {
            look_every: Duration::from_secs(60),
            pause: Duration::from_secs(1),
        }
    }
}

/// How often to look again at once after Asterisk has changed something. After that, it can wait.
const LOOKS_AFTER_CHANGES: usize = 5;

/// How many changes to ask for before looking at the hints again.
const CHANGES_AT_ONCE: usize = 50;

/// When every mailbox has the same trouble, a few of them say enough.
const PROBLEMS_LOGGED: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoicemailState {
    Ready,
    /// No messages are taken.
    Full,
    Unreadable,
}

impl VoicemailState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Full => "full",
            Self::Unreadable => "unreadable",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Health {
    pub state: VoicemailState,
    /// What all messages together take, as far as it is known.
    pub bytes: u64,
}

/// The messages, for everyone who wants to know about them or have them changed.
pub struct Voicemail {
    store: Store,
    rules: VoicemailRules,
    health: Mutex<Health>,
    look: Notify,
}

impl Voicemail {
    pub fn new(rules: VoicemailRules) -> Self {
        Self {
            store: Store::new(rules.dir.clone()),
            rules,
            health: Mutex::new(Health {
                // Until the first look, nothing is known.
                state: VoicemailState::Unreadable,
                bytes: 0,
            }),
            look: Notify::new(),
        }
    }

    pub fn rules(&self) -> &VoicemailRules {
        &self.rules
    }

    pub fn health(&self) -> Health {
        *self.health.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set_health(&self, health: Health) {
        *self.health.lock().unwrap_or_else(PoisonError::into_inner) = health;
    }

    /// Call this when the database says that something is wanted. Nobody has to wait for it.
    pub fn look_soon(&self) {
        self.look.notify_one();
    }

    pub async fn open(&self, place: &MessagePlace) -> Result<Recording, StoreError> {
        self.store.open(&place.mailbox, &place.message).await
    }
}

/// Runs a part that nothing else depends on, and starts it again if it ends.
pub async fn keep_running<F>(part: &'static str, pause: Duration, start: impl Fn() -> F)
where
    F: Future<Output = ()> + Send + 'static,
{
    loop {
        // A set stops what is in it when it is dropped, a handle would not.
        let mut running = JoinSet::new();
        running.spawn(start());
        let ended = running.join_next().await;
        // A panic has already been printed, with its place in the code.
        let panicked = matches!(ended, Some(Err(error)) if error.is_panic());
        error!(
            part,
            panicked, "this part ended unexpectedly. It starts again, and calls carry on"
        );
        sleep(pause).await;
    }
}

pub struct Keeper {
    pub voicemail: Arc<Voicemail>,
    pub db: Db,
    pub applier: Applier,
    pub control: Arc<dyn Control>,
    /// There are messages to be mailed.
    pub mail: Arc<Notify>,
    pub timing: VoicemailTiming,
}

/// What a keeper knows from one look to the next.
#[derive(Default)]
struct Memory {
    /// Mailboxes that someone has listened to since they were last read.
    explained: HashSet<MailboxId>,
    greetings: HashMap<MailboxId, Greeting>,
    callers: Callers,
    /// What the log has been told already.
    problems: Vec<String>,
    complaints: Complaints,
}

impl Keeper {
    /// Runs until it is stopped from outside. The hints stay where they are if it ends.
    pub async fn run(self, hints: Arc<sync::Mutex<mpsc::Receiver<MailboxChanged>>>) {
        let mut hints = hints.lock().await;
        let mut status = self.control.status();
        let mut memory = Memory::default();
        loop {
            status.mark_unchanged();
            for _ in 0..LOOKS_AFTER_CHANGES {
                match self.look(&mut memory).await {
                    Ok(changed) if changed => {}
                    Ok(_) => break,
                    Err(error) => {
                        let problem = format!("the messages could not be followed: {error}");
                        memory.complaints.add(&problem);
                        break;
                    }
                }
                sleep(self.timing.pause).await;
                self.take_hints(&mut hints, &mut memory).await;
            }
            sleep(self.timing.pause).await;
            tokio::select! {
                hint = hints.recv() => match hint {
                    Some(hint) => self.take(hint, &mut memory).await,
                    // Asterisk's side is gone, and the service will stop.
                    None => sleep(self.timing.look_every).await,
                },
                () = self.voicemail.look.notified() => {}
                () = connected(&mut status) => {}
                () = sleep(self.timing.look_every) => {}
            }
            self.take_hints(&mut hints, &mut memory).await;
        }
    }

    async fn take_hints(&self, hints: &mut mpsc::Receiver<MailboxChanged>, memory: &mut Memory) {
        while let Ok(hint) = hints.try_recv() {
            self.take(hint, memory).await;
        }
    }

    async fn take(&self, hint: MailboxChanged, memory: &mut Memory) {
        let MailboxReason::Listened(device) = hint.reason else {
            return;
        };
        let recorded = self.db.record_listening(&hint.mailbox, device.as_ref());
        if let Err(error) = recorded.await {
            let problem = format!("could not record that someone listened: {error}");
            memory.complaints.add(&problem);
            // What changed there is then recorded as a change by a phone.
            return;
        }
        memory.explained.insert(hint.mailbox);
    }

    /// Looks at everything once. Says whether Asterisk has changed something since.
    async fn look(&self, memory: &mut Memory) -> Result<bool, DbError> {
        let now = SystemTime::now();
        if self.db.end_erasing(now).await? {
            self.applier.update_directory();
        }
        let expects_messages = self.db.has_voicemail().await?;
        let scan = self.voicemail.store.scan(expects_messages).await;
        self.judge(scan.as_ref(), memory);
        // Without a scan, some callers may still have waited for long enough.
        let nothing = Scan::default();
        let scan_or_nothing = scan.as_ref().unwrap_or(&nothing);
        memory.callers.add(&scan_or_nothing.found, now);
        if let Ok(scan) = &scan {
            let unknown = &scan.found.unknown;
            memory
                .greetings
                .retain(|mailbox, _| unknown.contains(mailbox));
            let greetings = scan.greetings.iter();
            memory
                .greetings
                .extend(greetings.map(|(mailbox, greeting)| (mailbox.clone(), *greeting)));
        }
        self.applier.set_facts(Facts {
            greetings: memory.greetings.clone(),
            refused_callers: memory.callers.refused(now),
        });
        let Ok(scan) = scan else {
            return Ok(false);
        };

        let keep_for = self.voicemail.rules.keep_for;
        let followed = self
            .db
            .follow_files(&scan.found, &memory.explained, keep_for, now);
        if followed.await? {
            self.mail.notify_one();
        }
        let unknown = &scan.found.unknown;
        memory.explained.retain(|mailbox| unknown.contains(mailbox));
        let may_move = scan.free >= self.voicemail.rules.free_to_move;
        self.change(&scan.found, may_move, memory).await
    }

    /// For the status and the log.
    fn judge(&self, scan: Result<&Scan, &StoreError>, memory: &mut Memory) {
        let rules = &self.voicemail.rules;
        let (health, problems) = match scan {
            Ok(scan) => {
                let state = if scan.is_unreadable {
                    VoicemailState::Unreadable
                } else if scan.bytes >= rules.space || scan.free < rules.free_to_record {
                    VoicemailState::Full
                } else {
                    VoicemailState::Ready
                };
                let bytes = scan.bytes;
                (Health { state, bytes }, scan.problems.clone())
            }
            Err(error) => {
                let state = VoicemailState::Unreadable;
                let bytes = self.voicemail.health().bytes;
                (Health { state, bytes }, vec![error.to_string()])
            }
        };
        let before = self.voicemail.health();
        self.voicemail.set_health(health);
        // Only what is new, because this happens every minute.
        let new = problems.iter().filter(|p| !memory.problems.contains(p));
        for problem in new.take(PROBLEMS_LOGGED) {
            warn!(problem, "there is trouble with the messages on the disk");
        }
        memory.problems = problems;
        match (before.state, health.state) {
            (before, now) if before == now => {}
            (_, VoicemailState::Full) => warn!(
                bytes = health.bytes,
                "voicemail is full: no messages are taken until there is space again"
            ),
            (_, VoicemailState::Unreadable) => {
                warn!("messages cannot be shown or mailed. Asterisk still takes them");
            }
            (_, VoicemailState::Ready) => info!("voicemail is ready"),
        }
    }

    /// Asks Asterisk for what is wanted. Says whether it has done any of it.
    async fn change(
        &self,
        found: &Found,
        may_move: bool,
        memory: &mut Memory,
    ) -> Result<bool, DbError> {
        let mut has_changed = false;
        let mut busy = HashSet::new();
        let wanted = self.db.wanted_changes().await?;
        let mut asked = 0;
        for wanted in &wanted {
            // Asterisk loses a message that it cannot copy. To delete one, it copies nothing.
            let is_possible = may_move || wanted.wanted == Wanted::Delete;
            let Some(change) = to_ask(wanted, found).filter(|_| is_possible) else {
                continue;
            };
            if busy.contains(&wanted.mailbox) {
                continue;
            }
            if asked == CHANGES_AT_ONCE {
                break;
            }
            asked += 1;
            match self.control.change_message(change).await {
                Ok(Changed::Done) => has_changed = true,
                // When they hang up, there is a hint.
                Ok(Changed::NotNow) => {
                    busy.insert(wanted.mailbox.clone());
                }
                Ok(Changed::Failed) => {
                    let problem = "Asterisk could not move or delete a message. It is tried again";
                    memory.complaints.add(problem);
                }
                // It is tried again when Asterisk is back.
                Err(ControlError::Unreachable | ControlError::SignIn) => break,
                Err(error @ ControlError::Refused(_)) => {
                    let problem = format!("a message was not moved or deleted: {error}");
                    memory.complaints.add(&problem);
                    break;
                }
            }
        }
        Ok(has_changed)
    }
}

/// `None` if there is nothing to ask for, because the message is not known to be there.
fn to_ask(wanted: &WantedChange, found: &Found) -> Option<MessageChange> {
    let messages = found.mailboxes.get(&wanted.mailbox)?;
    let message = messages.iter().find(|found| found.id == wanted.message)?;
    let to = match wanted.wanted {
        Wanted::Delete => None,
        Wanted::Heard if message.folder.is_heard() => return None,
        Wanted::Heard => Some(Folder::Old),
    };
    Some(MessageChange {
        mailbox: wanted.mailbox.clone(),
        folder: message.folder,
        message: message.id.clone(),
        to,
    })
}

async fn connected(status: &mut watch::Receiver<Status>) {
    loop {
        if status.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
        if *status.borrow_and_update() == Status::Connected {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt};

    use super::*;
    use crate::{
        db::{Caller, Owner},
        types::MessageId,
        voicemail::{
            office::{Office, ago, lock, rules, until},
            sample::{Sample, recording, remove_message},
        },
    };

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
        async fn want(&self, id: &MessageId, wanted: Wanted) {
            let by = Caller::admin();
            let wants = self.db.want(&by, Owner::Everyone, id, wanted);
            wants.await.unwrap();
            self.voicemail.look_soon();
        }

        async fn hint(&self, mailbox: &MailboxId, reason: MailboxReason) {
            let mailbox = mailbox.clone();
            let hint = MailboxChanged { mailbox, reason };
            self.hints.send(hint).await.unwrap();
        }

        fn names(&self, mailbox: &MailboxId, folder: &str) -> Vec<String> {
            let names = fs::read_dir(self.folder(mailbox, folder)).into_iter();
            let mut names: Vec<String> = names
                .flatten()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }

        fn directory(&self) -> String {
            fs::read_to_string(self.dir.path().join("generated/directory.conf")).unwrap()
        }
    }

    #[tokio::test]
    async fn a_new_message_shows_up_after_a_hint() {
        let office = Office::new().await;
        let (mailbox, _) = office.add("101").await;
        office.leave(&mailbox, &Sample::new(ago(60), 1));
        office.keep();
        // The first look needs no hint.
        office.until_there_are("101", 1).await;
        office.until_state(VoicemailState::Ready).await;
        let bytes = recording(9).len() + Sample::new(ago(60), 1).text().len();
        assert_eq!(
            office.voicemail.health().bytes,
            u64::try_from(bytes).unwrap()
        );

        office.leave(&mailbox, &Sample::new(ago(30), 2));
        office.hint(&mailbox, MailboxReason::Left).await;
        office.until_there_are("101", 2).await;
        assert_eq!(office.record().await[0], "create_extension");
    }

    #[tokio::test]
    async fn what_someone_wants_is_done_by_asterisk() {
        let office = Office::new().await;
        let (mailbox, _) = office.add("101").await;
        for counter in 0..3 {
            office.leave(
                &mailbox,
                &Sample::new(ago(60) + u64::from(counter), counter),
            );
        }
        office.keep();
        office.until_there_are("101", 3).await;
        // Newest first.
        let messages = office.messages("101").await;
        office.want(&messages[2].id, Wanted::Delete).await;
        office.want(&messages[1].id, Wanted::Heard).await;
        until(|| async {
            let inbox = office.names(&mailbox, "INBOX") == ["msg0000.txt", "msg0000.wav"];
            let old = office.names(&mailbox, "Old") == ["msg0000.txt", "msg0000.wav"];
            (inbox && old).then_some(())
        })
        .await;
        until(|| async {
            office
                .db
                .wanted_changes()
                .await
                .unwrap()
                .is_empty()
                .then_some(())
        })
        .await;
        let now = office.messages("101").await;
        let heard: Vec<_> = now.iter().map(|m| (&m.id, m.heard)).collect();
        assert_eq!(heard, [(&messages[0].id, false), (&messages[1].id, true)]);
        // Nobody else did it.
        let record = office.record().await;
        assert!(!record.contains(&"voicemail_changed_by_phone".into()));
    }

    /// Asterisk remembers messages by their position while someone listens.
    #[tokio::test]
    async fn nothing_changes_while_someone_listens() {
        let office = Office::new().await;
        let (mailbox, desk) = office.add("101").await;
        let (other, _) = office.add("102").await;
        office.leave(&mailbox, &Sample::new(ago(60), 1));
        office.leave(&mailbox, &Sample::new(ago(50), 2));
        office.leave(&other, &Sample::new(ago(40), 3));
        office.keep();
        office.until_there_are("101", 2).await;
        office.until_there_are("102", 1).await;
        lock(&office.asterisk.listening).insert(mailbox.clone());
        for message in office.messages("101").await {
            office.want(&message.id, Wanted::Delete).await;
        }
        let elsewhere = office.messages("102").await;
        office.want(&elsewhere[0].id, Wanted::Delete).await;
        // Someone who listens does not keep others waiting. For them, the messages are gone.
        until(|| async { office.names(&other, "INBOX").is_empty().then_some(()) }).await;
        assert!(office.messages("101").await.is_empty());
        assert_eq!(office.names(&mailbox, "INBOX").len(), 4);

        lock(&office.asterisk.listening).clear();
        office
            .hint(&mailbox, MailboxReason::Listened(Some(desk)))
            .await;
        until(|| async { office.names(&mailbox, "INBOX").is_empty().then_some(()) }).await;
        // They can be gone before the hint has been looked at.
        let listened = "listen_voicemail".to_owned();
        until(|| async { office.record().await.contains(&listened).then_some(()) }).await;
    }

    #[tokio::test]
    async fn listening_with_a_phone_is_in_the_record_once() {
        let office = Office::new().await;
        let (mailbox, desk) = office.add("101").await;
        let sample = Sample::new(ago(60), 1);
        office.leave(&mailbox, &sample);
        office.keep();
        office.until_there_are("101", 1).await;
        let volume = office.folder(&mailbox, "");
        remove_message(&volume, "INBOX", &sample.msg_id());
        office
            .hint(&mailbox, MailboxReason::Listened(Some(desk)))
            .await;
        office.until_there_are("101", 0).await;
        assert_eq!(office.record().await[0], "listen_voicemail");
        // This time the hint gets lost.
        let sample = Sample::new(ago(50), 2);
        office.leave(&mailbox, &sample);
        office.hint(&mailbox, MailboxReason::Left).await;
        office.until_there_are("101", 1).await;
        remove_message(&volume, "INBOX", &sample.msg_id());
        office.voicemail.look_soon();
        office.until_there_are("101", 0).await;
        assert_eq!(office.record().await[0], "voicemail_changed_by_phone");
    }

    #[tokio::test]
    async fn what_is_wanted_is_done_when_asterisk_is_back() {
        let office = Office::new().await;
        let (mailbox, _) = office.add("101").await;
        office.leave(&mailbox, &Sample::new(ago(60), 1));
        office.asterisk.status.send_replace(Status::Unreachable);
        office.keep();
        office.until_there_are("101", 1).await;
        let id = office.messages("101").await.remove(0).id;
        office.want(&id, Wanted::Delete).await;
        sleep(Duration::from_millis(100)).await;
        assert_eq!(office.names(&mailbox, "INBOX").len(), 2);
        office.asterisk.status.send_replace(Status::Connected);
        until(|| async { office.names(&mailbox, "INBOX").is_empty().then_some(()) }).await;
    }

    /// Whether someone has heard them or not.
    #[tokio::test]
    async fn messages_are_deleted_when_their_time_is_up() {
        let office = Office::with(VoicemailRules {
            keep_for: 2 * crate::voicemail::DAY,
            ..rules()
        })
        .await;
        let (mailbox, _) = office.add("101").await;
        let days = |days: u64| ago(days * 86_400);
        for (folder, position, time) in [
            ("INBOX", 0, days(3)),
            ("INBOX", 1, days(1)),
            ("Old", 0, days(3) + 1),
            ("Old", 1, days(1) + 1),
        ] {
            let sample = Sample::new(time, position);
            let folder = office.folder(&mailbox, folder);
            sample.put(&folder, position).unwrap();
        }
        office.keep();
        until(|| async {
            let one = ["msg0000.txt", "msg0000.wav"];
            let is_done = office.names(&mailbox, "INBOX") == one
                && office.names(&mailbox, "Old") == one
                && office.messages("101").await.len() == 2;
            is_done.then_some(())
        })
        .await;
        let two_days_ago = SystemTime::now() - 2 * crate::voicemail::DAY;
        for message in office.messages("101").await {
            assert!(message.left_at > two_days_ago, "{message:?}");
        }
        assert_eq!(office.record().await[0], "delete_voicemail");
        // Nobody did that by hand.
        assert!(
            !office
                .record()
                .await
                .contains(&"voicemail_changed_by_phone".into())
        );
    }

    #[tokio::test]
    async fn nobody_can_read_the_folder() {
        let office = Office::new().await;
        let (mailbox, _) = office.add("101").await;
        office.leave(&mailbox, &Sample::new(ago(60), 1));
        office.keep();
        office.until_there_are("101", 1).await;
        let boxes = office.dir.path().join("voicemail/boxes");
        fs::set_permissions(&boxes, fs::Permissions::from_mode(0o000)).unwrap();
        // Whoever may read everything anyway cannot try this.
        if fs::read_dir(&boxes).is_err() {
            office.voicemail.look_soon();
            office.until_state(VoicemailState::Unreadable).await;
            // It is not known that they are gone, and phones are not affected.
            assert_eq!(office.messages("101").await.len(), 1);
            office.add("102").await;
            assert!(office.applier.apply_with_voicemail().await);
        }
        fs::set_permissions(&boxes, fs::Permissions::from_mode(0o755)).unwrap();
        office.voicemail.look_soon();
        office.until_state(VoicemailState::Ready).await;

        // The volume is not mounted.
        fs::rename(&boxes, office.dir.path().join("away")).unwrap();
        office.voicemail.look_soon();
        office.until_state(VoicemailState::Unreadable).await;
        assert_eq!(office.messages("101").await.len(), 1);
    }

    #[tokio::test]
    async fn the_disk_is_full() {
        let office = Office::with(VoicemailRules {
            free_to_record: u64::MAX,
            free_to_move: u64::MAX,
            ..rules()
        })
        .await;
        let (mailbox, _) = office.add("101").await;
        office.leave(&mailbox, &Sample::new(ago(60), 1));
        office.leave(&mailbox, &Sample::new(ago(50), 2));
        office.keep();
        office.until_there_are("101", 2).await;
        office.until_state(VoicemailState::Full).await;
        let messages = office.messages("101").await;
        office.want(&messages[0].id, Wanted::Heard).await;
        office.want(&messages[1].id, Wanted::Delete).await;
        // Deleting makes space. Moving would need some.
        until(|| async { (office.names(&mailbox, "INBOX").len() == 2).then_some(()) }).await;
        sleep(Duration::from_millis(100)).await;
        assert!(office.names(&mailbox, "Old").is_empty());
        assert_eq!(lock(&office.asterisk.asked).len(), 1);
        // For everyone who looks, it is heard.
        assert!(office.messages("101").await[0].heard);
    }

    #[tokio::test]
    async fn the_messages_take_all_the_space_they_may() {
        let office = Office::with(VoicemailRules {
            space: 200_000,
            ..rules()
        })
        .await;
        let (mailbox, _) = office.add("101").await;
        office.leave(&mailbox, &Sample::new(ago(60), 1));
        office.keep();
        office.until_state(VoicemailState::Ready).await;
        office.leave(&mailbox, &Sample::new(ago(50), 2));
        office.voicemail.look_soon();
        office.until_state(VoicemailState::Full).await;
        for message in office.messages("101").await {
            office.want(&message.id, Wanted::Delete).await;
        }
        office.until_state(VoicemailState::Ready).await;
    }

    #[tokio::test]
    async fn the_dialplan_learns_of_greetings_and_of_callers_who_have_to_wait() {
        let office = Office::new().await;
        let (mailbox, _) = office.add("101").await;
        let started = ago(60);
        for counter in 0..10 {
            office.leave(&mailbox, &Sample::new(started, counter));
        }
        fs::write(office.folder(&mailbox, "unavail.wav"), recording(1)).unwrap();
        office.keep();
        until(|| async { office.directory().contains("greeting=yes\n").then_some(()) }).await;
        until(|| async {
            let path = office.dir.path().join("generated/voicemail_callers.conf");
            let until = started + 3_600;
            let expected = format!("[c61299990000]\nuntil={until}\n");
            let text = fs::read_to_string(path).unwrap();
            text.contains(&expected).then_some(())
        })
        .await;
        // While nothing can be read, the greeting is still there.
        fs::rename(
            office.dir.path().join("voicemail/boxes"),
            office.dir.path().join("away"),
        )
        .unwrap();
        office.voicemail.look_soon();
        office.until_state(VoicemailState::Unreadable).await;
        assert!(office.applier.apply_with_voicemail().await);
        assert!(office.directory().contains("greeting=yes\n"));
    }

    #[tokio::test]
    async fn the_mailer_is_told_of_messages_for_it() {
        let office = Office::new().await;
        let (mailbox, _) = office.add("101").await;
        let (to, change) = ("sam@office.example", Default::default());
        office.mail_to("101", to, change).await;
        office.keep();
        office.leave(&mailbox, &Sample::new(ago(60), 1));
        office.hint(&mailbox, MailboxReason::Left).await;
        tokio::time::timeout(Duration::from_secs(20), office.mail.notified())
            .await
            .unwrap();
        assert_eq!(
            office.db.due_mails(SystemTime::now()).await.unwrap().len(),
            1
        );
    }

    /// A mistake in here must not stop the service, and must not be the end of voicemail either.
    #[tokio::test]
    async fn a_part_that_ends_starts_again() {
        let starts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = starts.clone();
        let running = tokio::spawn(keep_running("test", Duration::from_millis(1), move || {
            let count = count.clone();
            async move {
                let start = count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                match start {
                    0 => panic!("this is part of the test"),
                    1 => {}
                    _ => std::future::pending().await,
                }
            }
        }));
        until(|| async {
            let starts = starts.load(std::sync::atomic::Ordering::Relaxed);
            (starts == 3).then_some(())
        })
        .await;
        running.abort();
    }
}
