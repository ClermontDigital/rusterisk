use super::{
    super::{
        Caller, Owner, VoicemailChange,
        tests::{add, open},
        voicemail::tests::{
            DAY, KEEP, PATIENCE, SAM, ago, change, confirm, entry, follow, id_of, look, message,
            message_id, messages, number, record, want,
        },
    },
    *,
};
use crate::types::{DisplayName, new_device_id};

fn all(extension: ExtensionId, messages: Vec<FoundMessage>) -> Found {
    Found {
        mailboxes: HashMap::from([(extension, messages)]),
        ..Found::default()
    }
}

#[tokio::test]
async fn rows_follow_the_files() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    let id_101 = id_of(&db, "101").await;
    let since = ago(DAY);
    let (first, second) = (message(1, false, since), message(2, true, since));
    assert!(!look(&db, id_101, vec![second.clone(), first.clone()]).await);
    let shown = messages(&db, "101").await;
    let brief: Vec<_> = shown.iter().map(|m| (m.id, m.left_at, m.heard)).collect();
    assert_eq!(
        brief,
        [
            (second.id, second.left_at, true),
            (first.id, first.left_at, false)
        ]
    );
    assert_eq!(shown[1].seconds, 42);
    assert_eq!(shown[1].from_number, first.number);

    // The same again changes nothing, and is not worth an entry.
    let before = record(&db, 100).await;
    look(&db, id_101, vec![first, second]).await;
    assert_eq!(messages(&db, "101").await, shown);
    assert_eq!(record(&db, 100).await, before);

    // The first was marked and the second is gone, and nobody here has asked for either.
    let disk = all(id_101, vec![message(1, true, since)]);
    assert_eq!(follow(&db, &disk).await.unasked, 2);
    let now = messages(&db, "101").await;
    assert_eq!(now.len(), 1);
    assert_eq!((now[0].id, now[0].heard), (message_id(1), true));
    assert_eq!(record(&db, 100).await, before);
    assert_eq!(follow(&db, &disk).await.unasked, 0);
}

/// The engine has marked the message, and before anyone looks, it is to be deleted as well.
#[tokio::test]
async fn what_somebody_has_asked_for_is_no_surprise() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    let id_101 = id_of(&db, "101").await;
    let since = ago(DAY);
    look(&db, id_101, vec![message(1, false, since)]).await;
    for wanted in [Wanted::Heard, Wanted::Delete] {
        want(&db, message_id(1), wanted).await;
    }
    let before = record(&db, 100).await;
    let marked = all(id_101, vec![message(1, true, since)]);
    assert_eq!(follow(&db, &marked).await.unasked, 0);
    let delete = Task::Delete(id_101, message_id(1));
    assert_eq!(db.tasks().await.unwrap(), [delete]);
    assert_eq!(follow(&db, &all(id_101, vec![])).await.unasked, 0);
    assert!(db.tasks().await.unwrap().is_empty());
    assert_eq!(record(&db, 100).await, before);
}

/// Ninety days on both clocks, and never because the one on the wall was set to another year.
#[tokio::test]
async fn messages_go_when_their_time_is_up_and_not_when_a_clock_jumps() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    let id_101 = id_of(&db, "101").await;
    let start = SystemTime::now();
    let disk = all(id_101, vec![message(1, false, start)]);
    let look = async |now: SystemTime, elapsed: Option<Duration>| {
        let followed = db.follow_files(&disk, KEEP, now, elapsed).await;
        followed.unwrap();
        !db.tasks().await.unwrap().is_empty()
    };
    let hour = Duration::from_secs(60 * 60);
    assert!(!look(start, None).await);
    // The clock jumps by ten years, and later it is set right again.
    for _ in 0..3 {
        assert!(!look(start + 3650 * DAY, Some(hour)).await);
        assert!(!look(start, Some(hour)).await);
    }
    // A service that was away cannot say how long that was, so it counts for one day at most.
    for _ in 0..3 {
        assert!(!look(start + 3650 * DAY, None).await);
        assert!(!look(start, None).await);
    }

    // The time goes by. About three days have been counted already, all in the past of `start`.
    let mut now = start;
    let mut deleted_after = None;
    for day in 1..=95u32 {
        now += DAY;
        if look(now, Some(DAY)).await {
            deleted_after = Some(day);
            break;
        }
    }
    assert_eq!(
        deleted_after,
        Some(91),
        "it was left a second after the start"
    );
    assert_eq!(record(&db, 1).await, [entry("delete_voicemail", "system")]);
    // That is asked for once, however long the engine takes.
    assert!(look(now + DAY, Some(DAY)).await);
    let expected = [
        entry("delete_voicemail", "system"),
        entry("create_extension", "admin-token"),
    ];
    assert_eq!(record(&db, 2).await, expected);
}

/// Time that has gone by is not taken back when the clock on the wall is, and a message has its
/// time from when it was found.
#[tokio::test]
async fn a_clock_that_is_set_back_takes_no_time_back() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    let id_101 = id_of(&db, "101").await;
    let start = SystemTime::now();
    let long_ago = start - 100 * DAY;
    let disk = all(id_101, vec![message(1, false, long_ago)]);
    let look = async |disk: &Found, now: SystemTime, elapsed: Duration| {
        let followed = db.follow_files(disk, KEEP, now, Some(elapsed)).await;
        followed.unwrap();
        db.tasks().await.unwrap()
    };
    assert_eq!(look(&disk, start, DAY).await, []);
    assert_eq!(look(&disk, start + 89 * DAY, 89 * DAY).await, []);
    assert_eq!(look(&disk, start, DAY).await, []);
    let delete = [Task::Delete(id_101, message_id(1))];
    assert_eq!(look(&disk, start + DAY, DAY).await, delete);

    // One that is found now, as with a volume that was put back, is kept as long as any other.
    let both = vec![message(1, false, long_ago), message(2, false, long_ago)];
    let disk = all(id_101, both);
    for _ in 0..2 {
        assert_eq!(look(&disk, start + DAY, DAY).await, delete);
    }
}

#[tokio::test]
async fn too_many_heard_messages_make_room_oldest_first() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    let id_101 = id_of(&db, "101").await;
    let since = ago(DAY);
    let mut on_disk: Vec<_> = (3..=44).map(|n| message(n, true, since)).collect();
    // New ones do not go, even if they are older.
    on_disk.extend([message(1, false, since), message(2, false, since)]);
    look(&db, id_101, on_disk).await;
    let expected = [3, 4].map(|n| Task::Delete(id_101, message_id(n)));
    assert_eq!(db.tasks().await.unwrap(), expected);
    assert_eq!(record(&db, 1).await, [entry("delete_voicemail", "system")]);
}

/// From 40 new messages on, those that were mailed with their recording count as heard, and never
/// one that nobody has received.
#[tokio::test]
async fn room_is_made_only_for_what_someone_has_received() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    confirm(&db, "101", SAM).await;
    let id_101 = id_of(&db, "101").await;
    let since = ago(DAY);
    let new = |count: u32| -> Vec<_> { (1..=count).map(|n| message(n, false, since)).collect() };
    look(&db, id_101, new(39)).await;
    let due = db.due_mails(SystemTime::now(), PATIENCE).await.unwrap();
    assert_eq!(due.len(), 39);
    db.mail_sent(&[message_id(2)], true).await.unwrap();
    db.mail_sent(&[message_id(3)], false).await.unwrap();
    db.mail_sent(&[4, 5, 6].map(message_id), true)
        .await
        .unwrap();
    look(&db, id_101, new(39)).await;
    assert!(db.tasks().await.unwrap().is_empty());

    look(&db, id_101, new(41)).await;
    let expected = [2, 4].map(|n| Task::MarkHeard(id_101, message_id(n)));
    assert_eq!(db.tasks().await.unwrap(), expected);
    assert_eq!(record(&db, 1).await, [entry("mark_voicemail", "system")]);

    // Only four can go, so the administrator has to know.
    let nearly_full = async || db.stored().await.unwrap().extensions[0].nearly_full;
    assert!(!nearly_full().await);
    look(&db, id_101, new(49)).await;
    assert_eq!(db.tasks().await.unwrap().len(), 4);
    assert!(nearly_full().await);
}

/// Or it would stay, heard, for as long as heard messages stay.
#[tokio::test]
async fn a_message_whose_time_is_up_is_deleted_and_not_marked() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    confirm(&db, "101", SAM).await;
    let id_101 = id_of(&db, "101").await;
    let start = SystemTime::now();
    let hour = Duration::from_secs(60 * 60);
    let mut on_disk = vec![message(1, false, start - DAY)];
    on_disk.extend((2..=41).map(|n| message(n, false, start)));
    let disk = all(id_101, on_disk);
    db.follow_files(&disk, hour, start, None).await.unwrap();
    db.mail_sent(&[message_id(1)], true).await.unwrap();
    let later = db.follow_files(&disk, hour, start + hour, Some(hour));
    later.await.unwrap();
    let delete = [Task::Delete(id_101, message_id(1))];
    assert_eq!(db.tasks().await.unwrap(), delete);
}

/// What somebody has asked to have deleted is not in the way of new messages any more.
#[tokio::test]
async fn what_is_going_makes_no_other_message_count_as_heard() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    confirm(&db, "101", SAM).await;
    let id_101 = id_of(&db, "101").await;
    let since = ago(DAY);
    let new = |count: u32| -> Vec<_> { (1..=count).map(|n| message(n, false, since)).collect() };
    look(&db, id_101, new(39)).await;
    db.mail_sent(&[message_id(1)], true).await.unwrap();
    for n in [38, 39] {
        want(&db, message_id(n), Wanted::Delete).await;
    }
    look(&db, id_101, new(41)).await;
    let expected = [38, 39].map(|n| Task::Delete(id_101, message_id(n)));
    assert_eq!(db.tasks().await.unwrap(), expected);
}

/// A mail says that there is something new to hear.
#[tokio::test]
async fn only_a_new_message_of_an_open_mailbox_waits_for_its_mail() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    confirm(&db, "101", SAM).await;
    let id_101 = id_of(&db, "101").await;
    let since = ago(DAY);
    let due = async || {
        let due = db.due_mails(SystemTime::now(), PATIENCE).await;
        due.unwrap().len()
    };
    // It was heard before this service has seen it.
    assert!(!look(&db, id_101, vec![message(1, true, since)]).await);
    assert_eq!(due().await, 0);
    // It was heard before its mail went out, and nobody here has asked for that.
    let two = |heard: bool| vec![message(1, true, since), message(2, heard, since)];
    assert!(look(&db, id_101, two(false)).await);
    assert_eq!(due().await, 1);
    look(&db, id_101, two(true)).await;
    assert_eq!(due().await, 0);
    // It came while voicemail was switched off, as with a volume that was put back.
    let switch = |on: bool| VoicemailChange {
        on: Some(on),
        ..VoicemailChange::default()
    };
    change(&db, "101", switch(false)).await;
    let mut three = two(true);
    three.push(message(3, false, since));
    assert!(!look(&db, id_101, three).await);
    change(&db, "101", switch(true)).await;
    assert_eq!(due().await, 0);
}

/// What nobody may hear any more goes before what somebody only wants gone.
#[tokio::test]
async fn mailboxes_that_are_no_more_come_first() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    add(&db, "102").await.unwrap();
    let (old, other) = (id_of(&db, "101").await, id_of(&db, "102").await);
    let disk = Found {
        mailboxes: HashMap::from([
            (old, vec![message(1, false, ago(DAY))]),
            (other, vec![message(2, false, ago(2 * DAY))]),
        ]),
        ..Found::default()
    };
    follow(&db, &disk).await;
    want(&db, message_id(2), Wanted::Delete).await;
    let by = Caller::admin();
    db.delete_extension(&by, &number("101")).await.unwrap();
    let expected = [Task::Erase(old), Task::Delete(other, message_id(2))];
    assert_eq!(db.tasks().await.unwrap(), expected);
}

#[tokio::test]
async fn our_own_phones_are_named_and_nobody_else() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    let caller = add(&db, "102").await.unwrap();
    let by = Caller::admin();
    let name = DisplayName::parse("Alex").unwrap();
    db.rename_extension(&by, &number("102"), &name)
        .await
        .unwrap();
    let id_101 = id_of(&db, "101").await;
    let since = ago(DAY);
    let from = |n, device| FoundMessage {
        device,
        ..message(n, false, since)
    };
    let removed = new_device_id();
    let on_disk = vec![
        from(1, Some(caller.clone())),
        from(2, Some(removed)),
        from(3, None),
    ];
    look(&db, id_101, on_disk.clone()).await;
    let names = async || -> Vec<_> {
        let messages = messages(&db, "101").await;
        messages.into_iter().map(|m| m.from_name).collect()
    };
    assert_eq!(names().await, [None, None, Some(name.clone())]);

    // It stays what it was when the message came, whatever happens to the phone.
    let next = DisplayName::parse("Kim").unwrap();
    db.new_person(&by, &number("102"), &next).await.unwrap();
    db.delete_device(&by, &caller).await.unwrap();
    look(&db, id_101, on_disk).await;
    assert_eq!(names().await, [None, None, Some(name)]);
}

/// Someone restored a backup by hand. The message belongs to whoever had it first.
#[tokio::test]
async fn a_message_in_two_mailboxes_counts_once() {
    let (_dir, db) = open().await;
    for extension in ["101", "102"] {
        add(&db, extension).await.unwrap();
    }
    let boxes = [id_of(&db, "101").await, id_of(&db, "102").await];
    let since = ago(DAY);
    look(&db, boxes[1], vec![message(1, false, since)]).await;
    let disk = Found {
        mailboxes: HashMap::from([
            (
                boxes[0],
                vec![message(1, false, since), message(2, false, since)],
            ),
            (boxes[1], vec![message(1, false, since)]),
        ]),
        ..Found::default()
    };
    assert_eq!(follow(&db, &disk).await.doubles, 1);
    let messages_of = async |extension| -> Vec<_> {
        let messages = messages(&db, extension).await;
        messages.into_iter().map(|m| m.id).collect()
    };
    assert_eq!(messages_of("101").await, [message_id(2)]);
    assert_eq!(messages_of("102").await, [message_id(1)]);
}

/// The data is older than the files, or the files came from somewhere else. Nobody can hear such
/// messages, so they must not stay for good.
#[tokio::test]
async fn a_mailbox_that_belongs_to_nobody_goes_when_messages_of_its_age_go() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    let id_101 = id_of(&db, "101").await;
    let id = |n: u32| ExtensionId::parse(&format!("{n:032x}")).unwrap();
    let (stranger, unreadable, passing) = (id(1), id(2), id(3));
    let start = SystemTime::now();
    let disk = Found {
        mailboxes: HashMap::from([
            (id_101, vec![message(1, false, start)]),
            (stranger, vec![message(2, false, start - 1000 * DAY)]),
            (passing, vec![message(3, false, start)]),
        ]),
        unknown: HashSet::from([unreadable]),
        ..Found::default()
    };
    let look = async |disk: &Found, after: Duration, elapsed: Duration| {
        let followed = db.follow_files(disk, KEEP, start + after, Some(elapsed));
        let unknown = followed.await.unwrap().unknown;
        // The message of somebody who is known has its own time, which is not asked about here.
        let mut tasks = db.tasks().await.unwrap();
        tasks.retain(|task| matches!(task, Task::Erase(_)));
        (unknown, tasks)
    };
    // They are counted, nobody sees them, and nothing is asked of the engine yet, however old
    // their files say that they are: the time counts from when they were found.
    assert_eq!(look(&disk, Duration::ZERO, DAY).await, (3, vec![]));
    // The mailbox of somebody who is known is none of them.
    assert_eq!(messages(&db, "101").await.len(), 1);
    // One that goes by itself is nobody's worry any more.
    let mut disk = disk;
    disk.mailboxes.remove(&passing);
    assert_eq!(look(&disk, DAY, DAY).await, (2, vec![]));
    assert_eq!(look(&disk, 89 * DAY, 88 * DAY).await, (2, vec![]));
    // Not while this is an older copy of the database: the newer one may know whose they are.
    db.take_over(0, true).await.unwrap();
    assert_eq!(look(&disk, 91 * DAY, 2 * DAY).await, (2, vec![]));
    let newest = sqlx::query("UPDATE site SET older_since = NULL").execute(&db.pool);
    newest.await.unwrap();
    // After the time for which messages are kept, they go like a mailbox whose person has left.
    let erase = vec![Task::Erase(stranger), Task::Erase(unreadable)];
    assert_eq!(look(&disk, 92 * DAY, DAY).await, (0, erase.clone()));
    assert_eq!(look(&disk, 93 * DAY, DAY).await, (0, erase));
    db.mailbox_erased(stranger).await.unwrap();
    db.mailbox_erased(unreadable).await.unwrap();
    let left = all(id_101, vec![message(1, false, start)]);
    assert_eq!(look(&left, 93 * DAY, DAY).await, (0, vec![]));
}

/// Nobody may ever hear what was left for the person before them.
#[tokio::test]
async fn a_mailbox_is_to_be_erased_until_the_engine_says_that_it_is() {
    let (dir, db) = open().await;
    add(&db, "101").await.unwrap();
    let old = id_of(&db, "101").await;
    let disk = all(old, vec![message(1, false, ago(DAY))]);
    follow(&db, &disk).await;
    let by = Caller::admin();
    db.delete_extension(&by, &number("101")).await.unwrap();
    // Nobody can hear them any more, long before the files go.
    let place = db
        .message_place(&by, Owner::Everyone, &message_id(1), true)
        .await;
    assert!(matches!(place, Err(DbError::NotFound)));

    let erase = [Task::Erase(old)];
    assert_eq!(db.tasks().await.unwrap(), erase);
    db.close().await;
    let db = Db::open(&dir.path().join("test.db")).await.unwrap();
    // Neither time nor a volume that is empty or missing is a reason to forget it.
    for found in [&disk, &Found::default()] {
        let later = SystemTime::now() + 3650 * DAY;
        let followed = db.follow_files(found, KEEP, later, Some(KEEP)).await;
        followed.unwrap();
        assert_eq!(db.tasks().await.unwrap(), erase);
    }
    db.mailbox_erased(old).await.unwrap();
    follow(&db, &Found::default()).await;
    assert!(db.tasks().await.unwrap().is_empty());

    // It comes back with a volume from a backup.
    follow(&db, &disk).await;
    assert_eq!(db.tasks().await.unwrap(), erase);
    db.mailbox_erased(old).await.unwrap();
    // Whoever gets the number next is another extension, and nothing of that is erased by mistake.
    add(&db, "101").await.unwrap();
    let new = id_of(&db, "101").await;
    assert_ne!(new, old);
    db.mailbox_erased(new).await.unwrap();
    follow(&db, &all(new, vec![message(2, false, ago(DAY))])).await;
    assert!(db.tasks().await.unwrap().is_empty());
    assert_eq!(messages(&db, "101").await.len(), 1);
}
