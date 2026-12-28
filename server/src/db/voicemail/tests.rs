use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use super::{
    super::{
        Change, Claim, Followed, Found, FoundMessage, Made, NewConnection, Newcomer, Patience,
        Rights, Task,
        test_lines::make,
        tests::{add, new_code, open, pair},
    },
    *,
};
use crate::types::new_device_id;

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

pub async fn id_of(db: &Db, extension: &str) -> ExtensionId {
    let stored = db.stored().await.unwrap().extensions;
    let found = stored.into_iter().find(|e| e.number.as_str() == extension);
    found.unwrap().id
}

pub async fn follow(db: &Db, disk: &Found) -> Followed {
    let now = SystemTime::now();
    let elapsed = Some(Duration::from_secs(1));
    db.follow_files(disk, KEEP, now, elapsed).await.unwrap()
}

/// Says if there is mail to be sent.
pub async fn look(db: &Db, extension: ExtensionId, messages: Vec<FoundMessage>) -> bool {
    let disk = Found {
        mailboxes: HashMap::from([(extension, messages)]),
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

/// Another system that may do this with its extensions.
pub async fn connection(db: &Db, name: &str, rights: &[&str]) -> ConnectionId {
    let new = NewConnection {
        name: DisplayName::parse(name).unwrap(),
        rights: Rights::named(rights.iter().copied()).unwrap(),
        range: None,
        networks: Vec::new(),
        secret: SecretHash::of(name),
    };
    let added = make(db, &Change::AddConnection(Box::new(new))).await;
    match added.unwrap().made {
        Some(Made::Connection(id)) => id,
        other => panic!("{other:?}"),
    }
}

/// The extension belongs to this connection from now on, or to none.
pub fn hand(extension: &str, to: Option<ConnectionId>) -> Change {
    Change::HandOver {
        extension: number(extension),
        to,
    }
}

/// The person of this extension has a page in a browser.
async fn allow_page(db: &Db, extension: &str) {
    let page = Newcomer::Browser {
        number: number(extension),
        username: new_device_id(),
    };
    make(db, &Change::Newcomer(page)).await.unwrap();
}

/// The newest actions in the record, newest first, with who did them.
pub async fn record(db: &Db, count: usize) -> Vec<(String, String)> {
    let (entries, _) = db.audit(None, None, 100).await.unwrap();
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
    assert!(settings.on && settings.mail_link);
    assert!(!settings.mail_confirmed && !settings.mail_recording);
    assert!(settings.mail_to.is_none() && messages.is_empty());
    let unknown = db.voicemail(&number("102")).await;
    assert!(matches!(unknown, Err(DbError::NotFound)));
}

#[tokio::test]
async fn what_someone_wants_shows_at_once_and_stays_until_it_is_done() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    let id_101 = id_of(&db, "101").await;
    let since = ago(DAY);
    let both = vec![message(1, false, since), message(2, false, since)];
    look(&db, id_101, both.clone()).await;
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
    look(&db, id_101, both).await;
    assert_eq!(messages(&db, "101").await, shown);
    assert_eq!(
        db.tasks().await.unwrap(),
        [
            Task::MarkHeard(id_101, message_id(1)),
            Task::Delete(id_101, message_id(2)),
        ]
    );

    look(&db, id_101, vec![message(1, true, since)]).await;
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
    let id_101 = id_of(&db, "101").await;
    let since = ago(DAY);
    let both = vec![message(1, false, since), message(2, false, since)];
    assert!(look(&db, id_101, both).await);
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
    let (to, new) = (address(SAM), new_link("new"));
    assert!(!db.replace_link(&link.key, &to, &new).await.unwrap());
}

/// Which of these messages another system gets, asked for under this number.
async fn heard_by(db: &Db, system: ConnectionId, extension: &str, ids: &[MessageId]) -> Vec<usize> {
    let number = number(extension);
    let owner = Owner::Connection {
        id: system,
        number: &number,
    };
    let by = Caller::admin();
    let mut heard = Vec::new();
    for (n, id) in ids.iter().enumerate() {
        let place = db.message_place(&by, owner, id, false).await;
        match place {
            Ok(place) => {
                assert_eq!(place.number, number);
                heard.push(n + 1);
            }
            Err(DbError::NotFound) => {
                let changed = db.want(&by, owner, id, Wanted::Heard).await;
                assert!(matches!(changed, Err(DbError::NotFound)), "{changed:?}");
            }
            Err(other) => panic!("{other:?}"),
        }
    }
    let listed = db.voicemail_of(owner).await.unwrap();
    let listed: Vec<_> = listed.iter().map(|message| message.id).collect();
    let expected: Vec<_> = heard.iter().map(|n| ids[n - 1]).collect();
    assert_eq!(listed, expected, "the list and each message say the same");
    heard
}

/// Another system gets the messages of an extension that is its own, under the number of that
/// extension, and only while its person may have a page in a browser.
#[tokio::test]
async fn another_system_has_only_the_messages_of_its_own_people() {
    let (_dir, db) = open().await;
    for extension in ["101", "102"] {
        add(&db, extension).await.unwrap();
    }
    let (id_101, id_102) = (id_of(&db, "101").await, id_of(&db, "102").await);
    let since = ago(DAY);
    let disk = Found {
        mailboxes: HashMap::from([
            (id_101, vec![message(1, false, since)]),
            (id_102, vec![message(2, false, since)]),
        ]),
        ..Found::default()
    };
    follow(&db, &disk).await;
    let ids = [message_id(1), message_id(2)];
    let rights = ["people", "messages"];
    let first = connection(&db, "Platform", &rights).await;
    let second = connection(&db, "Roster", &rights).await;
    let nothing: [usize; 0] = [];

    make(&db, &hand("101", Some(first))).await.unwrap();
    // Whoever may get no ticket hears nothing.
    assert_eq!(heard_by(&db, first, "101", &ids).await, nothing);
    allow_page(&db, "101").await;
    allow_page(&db, "102").await;
    assert_eq!(heard_by(&db, first, "101", &ids).await, [1]);
    for (system, extension) in [(second, "101"), (first, "102"), (second, "102")] {
        let heard = heard_by(&db, system, extension, &ids).await;
        assert_eq!(heard, nothing, "{system:?} for {extension}");
    }

    // From one system to another: its page goes with the first, and so does what that hears.
    make(&db, &hand("101", Some(second))).await.unwrap();
    for system in [first, second] {
        assert_eq!(heard_by(&db, system, "101", &ids).await, nothing);
    }
    allow_page(&db, "101").await;
    assert_eq!(heard_by(&db, first, "101", &ids).await, nothing);
    assert_eq!(heard_by(&db, second, "101", &ids).await, [1]);

    // Somebody new under the same number has nothing for it to hear.
    let name = DisplayName::parse("Alex").unwrap();
    let by = Caller::admin();
    db.new_person(&by, &number("101"), &name).await.unwrap();
    allow_page(&db, "101").await;
    let new_id = id_of(&db, "101").await;
    let disk = Found {
        mailboxes: HashMap::from([(id_101, vec![message(1, false, since)])]),
        ..Found::default()
    };
    follow(&db, &disk).await;
    assert_eq!(heard_by(&db, second, "101", &ids).await, nothing);
    let disk = Found {
        mailboxes: HashMap::from([(new_id, vec![message(3, false, since)])]),
        ..Found::default()
    };
    follow(&db, &disk).await;
    let ids = [message_id(3)];
    assert_eq!(heard_by(&db, second, "101", &ids).await, [1]);
    // And taken back, it is the office's alone.
    make(&db, &hand("101", None)).await.unwrap();
    assert_eq!(heard_by(&db, second, "101", &ids).await, nothing);
    let everyone = db.message_place(&by, Owner::Everyone, &ids[0], false);
    assert!(everyone.await.is_ok());
}

/// What somebody has deleted is not expected on the disk any more.
#[tokio::test]
async fn only_messages_that_stay_are_expected_on_the_disk() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    assert!(!db.has_voicemail().await.unwrap());
    let id_101 = id_of(&db, "101").await;
    look(&db, id_101, vec![message(1, false, ago(DAY))]).await;
    assert!(db.has_voicemail().await.unwrap());
    want(&db, message_id(1), Wanted::Heard).await;
    assert!(db.has_voicemail().await.unwrap());
    want(&db, message_id(1), Wanted::Delete).await;
    assert!(!db.has_voicemail().await.unwrap());
}

/// Whoever had the address before must not be able to say yes for the one who has it now.
#[tokio::test]
async fn a_key_confirms_only_the_address_that_it_went_to() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    let eve = "eve@other.example";
    change(&db, "101", mail_to(Some(eve))).await;
    let link = new_link("key");
    let (extension, to) = (number("101"), address(eve));
    assert!(db.offer_confirmation(&extension, &to, &link).await.unwrap());
    change(&db, "101", mail_to(Some(SAM))).await;
    let confirmed = db.confirm_mail(&Caller::admin(), &link.key).await;
    assert!(matches!(confirmed, Err(DbError::InvalidLink)));
    let (settings, _) = db.voicemail(&number("101")).await.unwrap();
    assert!(!settings.mail_confirmed);

    // And an address that is confirmed is asked no more.
    confirm(&db, "101", SAM).await;
    let (to, again) = (address(SAM), new_link("again"));
    let offered = db.offer_confirmation(&extension, &to, &again).await;
    assert!(!offered.unwrap());
}

#[tokio::test]
async fn a_link_expires_and_can_be_replaced() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    confirm(&db, "101", SAM).await;
    let id_101 = id_of(&db, "101").await;
    look(&db, id_101, vec![message(1, false, ago(DAY))]).await;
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
        let id_101 = id_of(&db, "101").await;
        look(&db, id_101, vec![message(1, false, ago(DAY))]).await;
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

        // A mail that was given up does not go later, when all is as it was before.
        let (settings, _) = db.voicemail(&number("101")).await.unwrap();
        if !settings.mail_confirmed {
            confirm(&db, "101", SAM).await;
        }
        let as_before = VoicemailChange {
            on: Some(true),
            mail_link: Some(true),
            ..VoicemailChange::default()
        };
        change(&db, "101", as_before).await;
        let due = db.due_mails(SystemTime::now(), PATIENCE).await.unwrap();
        assert_eq!(!due.is_empty(), mail_waits, "{new:?}");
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
    let old_id = id_of(&db, "101").await;
    look(&db, old_id, vec![message(1, false, ago(DAY))]).await;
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

    let stored = db.stored().await.unwrap();
    let extension = &stored.extensions[0];
    assert_eq!(extension.name, name);
    let devices: Vec<_> = extension.devices.iter().map(|d| &d.username).collect();
    assert_eq!(devices, [&desk], "without {mobile}");
    // To the engine, this is somebody whom it has never known.
    assert_ne!(extension.id, old_id);
    assert!(extension.takes_messages);
    assert_eq!(db.tasks().await.unwrap(), [Task::Erase(old_id)]);

    assert!(db.device_with_token(&token).await.unwrap().is_none());
    assert!(pair(&db, &unused).await.is_err());
    let linked = db.linked_message(&link.key, true).await;
    assert!(matches!(linked, Err(DbError::InvalidLink)));
    let (settings, messages) = db.voicemail(&number("101")).await.unwrap();
    assert!(settings.mail_to.is_none() && !settings.mail_confirmed);
    assert!(messages.is_empty());
    // The files are still there for a while, and belong to nobody.
    look(&db, old_id, vec![message(1, false, ago(DAY))]).await;
    assert!(db.voicemail(&number("101")).await.unwrap().1.is_empty());

    let nobody = db.new_person(&by, &number("102"), &name).await;
    assert!(matches!(nobody, Err(DbError::NotFound)));
}

/// One bad row must not keep the messages of the others from being listed.
#[tokio::test]
async fn an_extension_with_a_damaged_id_holds_up_no_other() {
    let (_dir, db) = open().await;
    for extension in ["101", "102", "103"] {
        add(&db, extension).await.unwrap();
    }
    let good = id_of(&db, "103").await;
    for (extension, bad) in [("101", "../103"), ("102", "")] {
        let sql = "UPDATE extensions SET id = ? WHERE number = ?";
        let changed = sqlx::query(sql).bind(bad).bind(extension).execute(&db.pool);
        assert_eq!(changed.await.unwrap().rows_affected(), 1);
    }
    look(&db, good, vec![message(1, false, ago(DAY))]).await;
    assert_eq!(messages(&db, "103").await.len(), 1);
    // They can be deleted, and no folder can have had such a name.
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
    let id_101 = id_of(&db, "101").await;
    let since = ago(DAY);
    let both = vec![message(1, false, since), message(2, false, since)];
    look(&db, id_101, both).await;
    let disk = Found {
        mailboxes: HashMap::from([(id_101, vec![message(1, false, since)])]),
        unknown_messages: HashSet::from([message_id(2)]),
        ..Found::default()
    };
    follow(&db, &disk).await;
    assert_eq!(messages(&db, "101").await.len(), 2);
    let disk = Found {
        unknown: HashSet::from([id_101]),
        ..Found::default()
    };
    follow(&db, &disk).await;
    assert_eq!(messages(&db, "101").await.len(), 2);
    let newest = entry("create_extension", "admin-token");
    assert_eq!(record(&db, 1).await, [newest]);
}
