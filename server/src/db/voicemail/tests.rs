use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use super::{
    super::{
        Claim, Followed, Found, FoundMessage, Patience, Task,
        tests::{add, new_code, open, pair},
    },
    *,
};

pub const DAY: Duration = Duration::from_secs(24 * 60 * 60);
pub const KEEP: Duration = Duration::from_secs(90 * 24 * 60 * 60);
pub const PATIENCE: Patience = Patience {
    tries: 5,
    timeouts: 3,
    longest_wait: Duration::from_secs(60 * 60),
};
pub const SAM: &str = "sam@office.example";

pub fn number(text: &str) -> ExtensionNumber {
    ExtensionNumber::parse(text).unwrap()
}

pub fn address(text: &str) -> MailAddress {
    MailAddress::parse(text).unwrap()
}

pub fn ago(time: Duration) -> SystemTime {
    // As it is stored, without parts of a second.
    from_unix_seconds(unix_seconds(SystemTime::now() - time))
}

pub fn message_id(n: u32) -> MessageId {
    MessageId::parse(&format!("{n:032x}")).unwrap()
}

/// Message number `n`, which was left `n` seconds after `since`.
pub fn message(n: u32, heard: bool, since: SystemTime) -> FoundMessage {
    FoundMessage {
        id: message_id(n),
        left_at: since + Duration::from_secs(n.into()),
        seconds: 42,
        number: CallerNumber::parse("+61412345678"),
        device: None,
        heard,
    }
}

pub async fn mailbox(db: &Db, extension: &str) -> MailboxId {
    let stored = db.extensions().await.unwrap().extensions;
    let found = stored.into_iter().find(|e| e.number.as_str() == extension);
    found.unwrap().mailbox.unwrap().id
}

pub async fn follow(db: &Db, disk: &Found) -> Followed {
    let now = SystemTime::now();
    let elapsed = Some(Duration::from_secs(1));
    db.follow_files(disk, KEEP, now, elapsed).await.unwrap()
}

/// Says if there is mail to be sent.
pub async fn look(db: &Db, mailbox: MailboxId, messages: Vec<FoundMessage>) -> bool {
    let disk = Found {
        mailboxes: HashMap::from([(mailbox, messages)]),
        ..Found::default()
    };
    follow(db, &disk).await.is_mail_due
}

pub async fn messages(db: &Db, extension: &str) -> Vec<Message> {
    db.voicemail(&number(extension)).await.unwrap().1
}

pub async fn want(db: &Db, id: MessageId, wanted: Wanted) {
    db.want(&Caller::admin(), Owner::Everyone, &id, wanted)
        .await
        .unwrap();
}

pub async fn change(db: &Db, extension: &str, change: VoicemailChange) {
    db.change_voicemail(&Caller::admin(), &number(extension), &change)
        .await
        .unwrap();
}

pub fn mail_to(to: Option<&str>) -> VoicemailChange {
    VoicemailChange {
        mail_to: Some(to.map(address)),
        ..VoicemailChange::default()
    }
}

/// Has the messages mailed to this address, as if its owner had opened the link.
pub async fn confirm(db: &Db, extension: &str, to: &str) {
    change(db, extension, mail_to(Some(to))).await;
    let link = new_link(to);
    let offered = db
        .offer_confirmation(&number(extension), &address(to), &link)
        .await;
    assert!(offered.unwrap());
    db.confirm_mail(&Caller::admin(), &link.key).await.unwrap();
}

pub fn new_link(key: &str) -> NewLink {
    NewLink {
        key: SecretHash::of(key),
        expires_at: SystemTime::now() + 7 * DAY,
    }
}

/// Mails a link to Sam, who has to have a mail waiting for the message.
async fn mail_link(db: &Db, message: MessageId, link: &NewLink) {
    let claim = Claim {
        messages: &[message],
        to: &address(SAM),
        has_recording: false,
        link: Some(link),
        next_try: SystemTime::now(),
    };
    assert_eq!(db.claim_mail(claim).await.unwrap(), [message]);
}

/// The newest actions in the record, newest first, with who did them.
pub async fn record(db: &Db, count: usize) -> Vec<(String, String)> {
    let (entries, _) = db.audit(None, 100).await.unwrap();
    let entries = entries.into_iter().take(count);
    entries.map(|e| (e.action, e.who_kind)).collect()
}

pub fn entry(action: &str, who: &str) -> (String, String) {
    (action.into(), who.into())
}

#[tokio::test]
async fn new_extensions_take_messages() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    let (settings, messages) = db.voicemail(&number("101")).await.unwrap();
    assert!(settings.on && settings.desk_listening && settings.mail_link);
    assert!(!settings.mail_confirmed && !settings.mail_recording);
    assert!(settings.mail_to.is_none() && messages.is_empty());
    let unknown = db.voicemail(&number("102")).await;
    assert!(matches!(unknown, Err(DbError::NotFound)));
}

#[tokio::test]
async fn what_someone_wants_shows_at_once_and_stays_until_it_is_done() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    let box_101 = mailbox(&db, "101").await;
    let since = ago(DAY);
    let both = vec![message(1, false, since), message(2, false, since)];
    look(&db, box_101, both.clone()).await;
    for _ in 0..2 {
        want(&db, message_id(1), Wanted::Heard).await;
    }
    want(&db, message_id(2), Wanted::Delete).await;
    let (by, second) = (Caller::admin(), message_id(2));
    let again = db.want(&by, Owner::Everyone, &second, Wanted::Heard);
    assert!(matches!(again.await, Err(DbError::NotFound)));
    let expected = [
        entry("delete_voicemail", "admin-token"),
        entry("mark_voicemail", "admin-token"),
        entry("create_extension", "admin-token"),
    ];
    assert_eq!(record(&db, 3).await, expected);
    let shown = messages(&db, "101").await;
    assert_eq!(shown.len(), 1);
    assert!(shown[0].heard);

    // The engine has done nothing yet.
    look(&db, box_101, both).await;
    assert_eq!(messages(&db, "101").await, shown);
    assert_eq!(
        db.tasks().await.unwrap(),
        [
            Task::MarkHeard(box_101, message_id(1)),
            Task::Delete(box_101, message_id(2)),
        ]
    );

    look(&db, box_101, vec![message(1, true, since)]).await;
    assert!(db.tasks().await.unwrap().is_empty());
    assert_eq!(messages(&db, "101").await, shown);
    // What someone asked for was recorded then, and nobody else did it.
    assert_eq!(record(&db, 3).await, expected);
}

#[tokio::test]
async fn everyone_has_only_their_own_messages() {
    let (_dir, db) = open().await;
    let desk = add(&db, "101").await.unwrap();
    let other = add(&db, "102").await.unwrap();
    confirm(&db, "101", SAM).await;
    let box_101 = mailbox(&db, "101").await;
    let since = ago(DAY);
    let both = vec![message(1, false, since), message(2, false, since)];
    assert!(look(&db, box_101, both).await);
    let (first, second) = (message_id(1), message_id(2));
    let link = new_link("key");
    mail_link(&db, first, &link).await;

    let by = Caller::admin();
    let wrong = SecretHash::of("wrong");
    for (owner, id, allowed) in [
        (Owner::Everyone, first, true),
        (Owner::Device(&desk), first, true),
        (Owner::Device(&other), first, false),
        (Owner::Link(&link.key), first, true),
        (Owner::Link(&link.key), second, false),
        (Owner::Link(&wrong), first, false),
    ] {
        let place = db.message_place(&by, owner, &id, true).await;
        assert_eq!(place.is_ok(), allowed, "{owner:?}");
        if !allowed {
            assert!(matches!(place, Err(DbError::NotFound)));
            let changed = db.want(&by, owner, &id, Wanted::Delete).await;
            assert!(matches!(changed, Err(DbError::NotFound)));
        }
    }
    assert_eq!(db.voicemail_of_device(&desk).await.unwrap().len(), 2);
    assert!(db.voicemail_of_device(&other).await.unwrap().is_empty());
    let linked = db.linked_message(&link.key, false).await.unwrap();
    assert_eq!(linked.message.id, first);
    let unknown = db.linked_message(&wrong, true).await;
    assert!(matches!(unknown, Err(DbError::InvalidLink)));

    // The link ends with the message, also while the engine still has that.
    want(&db, first, Wanted::Delete).await;
    let ended = db.linked_message(&link.key, true).await;
    assert!(matches!(ended, Err(DbError::InvalidLink)));
    let place = db.message_place(&by, Owner::Link(&link.key), &first, true);
    assert!(matches!(place.await, Err(DbError::NotFound)));
}

#[tokio::test]
async fn a_link_expires_and_can_be_replaced() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    confirm(&db, "101", SAM).await;
    let box_101 = mailbox(&db, "101").await;
    look(&db, box_101, vec![message(1, false, ago(DAY))]).await;
    let (id, to) = (message_id(1), address(SAM));
    let old = NewLink {
        expires_at: ago(Duration::from_secs(1)),
        ..new_link("old")
    };
    mail_link(&db, id, &old).await;
    let by = Caller::admin();
    let expired = db.linked_message(&old.key, false).await;
    assert!(matches!(expired, Err(DbError::LinkExpired)));
    let place = db.message_place(&by, Owner::Link(&old.key), &id, false);
    assert!(matches!(place.await, Err(DbError::NotFound)));

    let linked = db.linked_message(&old.key, true).await.unwrap();
    assert_eq!(linked.mail.unwrap().0.expose(), to.expose());
    let new = new_link("new");
    let eve = address("eve@other.example");
    assert!(!db.replace_link(&old.key, &eve, &new).await.unwrap());
    assert!(db.replace_link(&old.key, &to, &new).await.unwrap());
    assert!(db.linked_message(&new.key, false).await.is_ok());
    let ended = db.linked_message(&old.key, true).await;
    assert!(matches!(ended, Err(DbError::InvalidLink)));
}

#[tokio::test]
async fn links_and_waiting_mails_end_with_what_they_were_for() {
    let off = VoicemailChange {
        on: Some(false),
        ..VoicemailChange::default()
    };
    let no_links = VoicemailChange {
        mail_link: Some(false),
        ..VoicemailChange::default()
    };
    // Whether someone is told, whether the link still works, and whether the mail still waits.
    for (new, told, link_works, mail_waits) in [
        (off, false, false, false),
        (no_links, false, false, true),
        (mail_to(None), true, false, false),
        (mail_to(Some(SAM)), false, true, true),
    ] {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        confirm(&db, "101", SAM).await;
        let box_101 = mailbox(&db, "101").await;
        look(&db, box_101, vec![message(1, false, ago(DAY))]).await;
        let link = new_link("key");
        mail_link(&db, message_id(1), &link).await;

        change(&db, "101", new.clone()).await;
        let now = SystemTime::now();
        let notices = db.due_notices(now, PATIENCE).await.unwrap();
        assert_eq!(!notices.is_empty(), told, "{new:?}");
        let linked = db.linked_message(&link.key, false).await;
        assert_eq!(linked.is_ok(), link_works, "{new:?}");
        let due = db.due_mails(now, PATIENCE).await.unwrap();
        assert_eq!(!due.is_empty(), mail_waits, "{new:?}");
        // Whatever happened, the message is still there.
        assert_eq!(messages(&db, "101").await.len(), 1);
    }
}

#[tokio::test]
async fn a_new_person_gets_nothing_of_the_one_before() {
    let (_dir, db) = open().await;
    let desk = add(&db, "101").await.unwrap();
    let used = new_code(&db, "101", DAY).await;
    let (mobile, token) = pair(&db, &used).await.unwrap();
    let unused = new_code(&db, "101", DAY).await;
    confirm(&db, "101", SAM).await;
    let old_box = mailbox(&db, "101").await;
    look(&db, old_box, vec![message(1, false, ago(DAY))]).await;
    let link = new_link("key");
    mail_link(&db, message_id(1), &link).await;

    let by = Caller::admin();
    let name = DisplayName::parse("Alex").unwrap();
    db.new_person(&by, &number("101"), &name).await.unwrap();
    assert_eq!(record(&db, 1).await, [entry("new_person", "admin-token")]);
    let notices = db.due_notices(SystemTime::now(), PATIENCE).await.unwrap();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].address.expose(), SAM);
    let subject = &notices[0].subject;
    assert!(
        subject.contains("Reception"),
        "the name they know: {subject}"
    );

    let stored = db.extensions().await.unwrap();
    let extension = &stored.extensions[0];
    assert_eq!(extension.name, name);
    let devices: Vec<_> = extension.devices.iter().map(|d| &d.username).collect();
    assert_eq!(devices, [&desk], "without {mobile}");
    let new_box = extension.mailbox.clone().unwrap();
    assert!(new_box.on);
    assert_ne!(new_box.id, old_box);
    assert_eq!(db.tasks().await.unwrap(), [Task::Erase(old_box)]);

    assert!(db.device_with_token(&token).await.unwrap().is_none());
    assert!(pair(&db, &unused).await.is_err());
    let linked = db.linked_message(&link.key, true).await;
    assert!(matches!(linked, Err(DbError::InvalidLink)));
    let (settings, messages) = db.voicemail(&number("101")).await.unwrap();
    assert!(settings.mail_to.is_none() && !settings.mail_confirmed);
    assert!(messages.is_empty());
    // The files are still there for a while, and belong to nobody.
    look(&db, old_box, vec![message(1, false, ago(DAY))]).await;
    assert!(db.voicemail(&number("101")).await.unwrap().1.is_empty());

    let nobody = db.new_person(&by, &number("102"), &name).await;
    assert!(matches!(nobody, Err(DbError::NotFound)));
}

/// One bad row must not keep anyone from calling, or the other messages from being listed.
#[tokio::test]
async fn a_damaged_mailbox_does_not_stop_calls() {
    let (_dir, db) = open().await;
    for extension in ["101", "102", "103"] {
        add(&db, extension).await.unwrap();
    }
    let good = mailbox(&db, "103").await;
    for (extension, bad) in [("101", 0), ("102", 4_294_967_296_i64)] {
        let sql = "UPDATE extensions SET mailbox = ? WHERE number = ?";
        let changed = sqlx::query(sql).bind(bad).bind(extension).execute(&db.pool);
        assert_eq!(changed.await.unwrap().rows_affected(), 1);
    }
    let stored = db.extensions().await.unwrap();
    assert_eq!(stored.extensions.len(), 3);
    assert_eq!(stored.extensions[0].mailbox, None);
    assert_eq!(stored.extensions[1].mailbox, None);
    assert_eq!(stored.problems.len(), 2);
    look(&db, good, vec![message(1, false, ago(DAY))]).await;
    assert_eq!(messages(&db, "103").await.len(), 1);
    // It is none, so nothing has to be erased for it.
    for extension in ["101", "102"] {
        db.delete_extension(&Caller::admin(), &number(extension))
            .await
            .unwrap();
    }
    assert!(db.tasks().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_message_that_cannot_be_read_stays_in_the_list() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    let box_101 = mailbox(&db, "101").await;
    let since = ago(DAY);
    let both = vec![message(1, false, since), message(2, false, since)];
    look(&db, box_101, both).await;
    let disk = Found {
        mailboxes: HashMap::from([(box_101, vec![message(1, false, since)])]),
        unknown_messages: HashSet::from([message_id(2)]),
        ..Found::default()
    };
    follow(&db, &disk).await;
    assert_eq!(messages(&db, "101").await.len(), 2);
    let disk = Found {
        unknown: HashSet::from([box_101]),
        ..Found::default()
    };
    follow(&db, &disk).await;
    assert_eq!(messages(&db, "101").await.len(), 2);
    let newest = entry("create_extension", "admin-token");
    assert_eq!(record(&db, 1).await, [newest]);
}
