use std::net::{IpAddr, Ipv4Addr};

use jiff::tz::TimeZone;

use super::{
    super::{
        Caller, Changed, VoicemailChange, Wanted,
        test_lines::make,
        tests::{add, open},
        voicemail::tests::{
            DAY, PATIENCE, SAM, address, ago, change, confirm, connection, entry, hand, id_of,
            look, mail_to, message, message_id, new_link, number, record, want,
        },
    },
    *,
};
use crate::{mail::Caretaker, types::AccountName};

const MINUTE: Duration = Duration::from_secs(60);

fn claim<'a>(messages: &'a [MessageId], to: &'a MailAddress, next_try: SystemTime) -> Claim<'a> {
    Claim {
        messages,
        to,
        has_recording: false,
        link: None,
        next_try,
    }
}

/// Which mails can go out, with how often they were tried.
async fn due(db: &Db, now: SystemTime) -> Vec<(MessageId, u32)> {
    let due = db.due_mails(now, PATIENCE).await.unwrap();
    due.iter().map(|m| (m.message.id, m.tries)).collect()
}

#[tokio::test]
async fn nothing_is_mailed_before_the_address_is_confirmed() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    let (by, number, to) = (Caller::admin(), number("101"), address(SAM));
    change(&db, "101", mail_to(Some(SAM))).await;
    let now = SystemTime::now();
    let notices = db.due_notices(now, PATIENCE).await.unwrap();
    assert!(notices.is_empty(), "nobody had the messages before");
    let id_101 = id_of(&db, "101").await;
    let since = ago(DAY);
    let first = message(1, false, since);
    assert!(!look(&db, id_101, vec![first.clone()]).await);

    let expired = NewLink {
        expires_at: ago(Duration::from_secs(1)),
        ..new_link("expired")
    };
    let link = new_link("key");
    let eve = address("eve@other.example");
    for (link, to, is_offered) in [(&expired, &to, true), (&link, &eve, false)] {
        let offered = db.offer_confirmation(&number, to, link).await;
        assert_eq!(offered.unwrap(), is_offered);
    }
    let result = db.confirm_mail(&by, &expired.key).await;
    assert!(matches!(result, Err(DbError::LinkExpired)));
    let offered = db.offer_confirmation(&number, &to, &link).await;
    assert!(offered.unwrap());
    db.confirm_mail(&by, &link.key).await.unwrap();
    let again = db.confirm_mail(&by, &link.key).await;
    assert!(matches!(again, Err(DbError::InvalidLink)));
    assert_eq!(record(&db, 1).await, [entry("confirm_mail", "admin-token")]);

    // Only what came after that is mailed.
    let second = message(2, false, since);
    assert!(look(&db, id_101, vec![first, second]).await);
    assert_eq!(due(&db, now).await, [(message_id(2), 0)]);
}

/// Has four messages for Sam, and one that is too old.
async fn four_mails(db: &Db) -> [MessageId; 4] {
    add(db, "101").await.unwrap();
    confirm(db, "101", SAM).await;
    let since = ago(DAY);
    let mut on_disk: Vec<_> = (1..=4).map(|n| message(n, false, since)).collect();
    // This one is from before the server was away for a long time.
    on_disk.push(message(5, false, ago(4 * DAY)));
    look(db, id_of(db, "101").await, on_disk).await;
    [1, 2, 3, 4].map(message_id)
}

#[tokio::test]
async fn mails_are_sent_once_tried_again_and_given_up() {
    let (_dir, db) = open().await;
    let [sent, refused, hopeless, waiting] = four_mails(&db).await;
    let now = SystemTime::now();
    let all = [sent, refused, hopeless, waiting].map(|id| (id, 0));
    assert_eq!(due(&db, now).await, all);
    let to = address(SAM);
    let later = now + MINUTE;
    let claimed = db.claim_mail(claim(&[sent], &to, later)).await.unwrap();
    assert_eq!(claimed, [sent]);
    db.mail_sent(&[sent], true).await.unwrap();
    let again = db.claim_mail(claim(&[sent], &to, later)).await.unwrap();
    assert!(again.is_empty(), "it has been sent");

    for (id, tries) in [(refused, 1), (hopeless, PATIENCE.tries)] {
        for _ in 0..tries {
            let claimed = db.claim_mail(claim(&[id], &to, later)).await;
            assert_eq!(claimed.unwrap(), [id]);
            db.mail_refused(&[id], later).await.unwrap();
        }
    }
    assert_eq!(due(&db, now).await, [(waiting, 0)]);
    // The one that was tried less comes first, although it is newer.
    assert_eq!(due(&db, later).await, [(waiting, 0), (refused, 1)]);
    assert!(due(&db, now + 3 * DAY).await.is_empty());
    assert!(due(&db, later).await.iter().all(|(id, _)| *id != hopeless));
}

/// It may have arrived each time, so it does not go out again and again.
#[tokio::test]
async fn a_mail_without_an_answer_goes_out_three_times_at_most() {
    let (dir, db) = open().await;
    let [first, ..] = four_mails(&db).await;
    let to = address(SAM);
    let now = SystemTime::now();
    let is_due = async |db: &Db| due(db, now).await.iter().any(|(id, _)| *id == first);
    for _ in 0..PATIENCE.timeouts {
        assert!(is_due(&db).await);
        // This service stops, or the mail server never says a word.
        let claimed = db.claim_mail(claim(&[first], &to, now)).await;
        assert_eq!(claimed.unwrap(), [first]);
    }
    assert!(!is_due(&db).await);
    db.close().await;
    let db = Db::open(&dir.path().join("test.db")).await.unwrap();
    assert!(!is_due(&db).await);
    assert_eq!(due(&db, now).await.len(), 3);
}

#[tokio::test]
async fn a_mail_that_was_refused_does_not_count_as_one_without_an_answer() {
    let (_dir, db) = open().await;
    let [first, ..] = four_mails(&db).await;
    let to = address(SAM);
    let now = SystemTime::now();
    for _ in 1..PATIENCE.tries {
        let claimed = db.claim_mail(claim(&[first], &to, now)).await;
        assert_eq!(claimed.unwrap(), [first]);
        db.mail_refused(&[first], now).await.unwrap();
    }
    let mails = db.due_mails(now, PATIENCE).await.unwrap();
    let mail = mails.iter().find(|m| m.message.id == first).unwrap();
    assert_eq!((mail.tries, mail.timeouts), (PATIENCE.tries - 1, 0));
}

/// Whatever happened since the mail was written.
#[tokio::test]
async fn a_mail_that_nobody_wants_any_more_does_not_go_out() {
    let no_change = VoicemailChange::default;
    let link = new_link("key");
    let (to, now) = (address(SAM), SystemTime::now());
    // What changes, and whether the mail has a link and a recording.
    for (new, (has_link, has_recording)) in [
        (mail_to(None), (false, false)),
        (mail_to(Some("alex@office.example")), (false, false)),
        (
            VoicemailChange {
                on: Some(false),
                ..no_change()
            },
            (false, false),
        ),
        (
            VoicemailChange {
                mail_link: Some(false),
                ..no_change()
            },
            (true, false),
        ),
        (
            VoicemailChange {
                mail_recording: Some(false),
                ..no_change()
            },
            (false, true),
        ),
    ] {
        let (_dir, db) = open().await;
        let [first, second, third, _] = four_mails(&db).await;
        let with_recording = VoicemailChange {
            mail_recording: Some(true),
            ..no_change()
        };
        change(&db, "101", with_recording).await;
        let written = |messages| Claim {
            has_recording,
            link: has_link.then_some(&link),
            ..claim(messages, &to, now)
        };
        // Someone hears one of three messages, and deletes another.
        want(&db, second, Wanted::Heard).await;
        want(&db, third, Wanted::Delete).await;
        let three = [first, second, third];
        // Two messages can never have the same link.
        let claimed = db.claim_mail(written(&three)).await.unwrap();
        assert_eq!(claimed, [first]);
        change(&db, "101", new.clone()).await;
        let claimed = db.claim_mail(written(&three)).await.unwrap();
        assert!(claimed.is_empty(), "{new:?}");
    }
}

/// The clock on the wall was wrong when the next try was planned.
#[tokio::test]
async fn no_mail_waits_for_years() {
    let (_dir, db) = open().await;
    let [first, ..] = four_mails(&db).await;
    let to = address(SAM);
    let now = SystemTime::now();
    let is_due = async || due(&db, now).await.contains(&(first, 1));
    let soon = now + PATIENCE.longest_wait;
    let claimed = db.claim_mail(claim(&[first], &to, soon)).await;
    assert_eq!(claimed.unwrap(), [first]);
    assert!(!is_due().await);
    db.mail_refused(&[first], now + 3650 * DAY).await.unwrap();
    assert!(is_due().await);
}

#[tokio::test]
async fn whoever_loses_the_mail_is_told_even_after_a_restart() {
    let (dir, db) = open().await;
    add(&db, "101").await.unwrap();
    confirm(&db, "101", SAM).await;
    change(&db, "101", mail_to(Some("alex@office.example"))).await;
    // This address was never confirmed, so nobody has to be told about it.
    change(&db, "101", mail_to(None)).await;
    db.close().await;

    let db = Db::open(&dir.path().join("test.db")).await.unwrap();
    let now = SystemTime::now();
    let notices = db.due_notices(now, PATIENCE).await.unwrap();
    assert_eq!(notices.len(), 1);
    let notice = &notices[0];
    assert_eq!(notice.address.expose(), SAM);
    let subject = "No more mail about voicemail for Reception (101)";
    assert_eq!(notice.subject, subject);
    let is_due = async |now| !db.due_notices(now, PATIENCE).await.unwrap().is_empty();
    let later = now + MINUTE;
    assert!(db.claim_notice(notice.id, later).await.unwrap());
    db.notice_refused(notice.id, later).await.unwrap();
    assert!(!is_due(now).await);
    assert!(is_due(later).await);
    db.forget_notices(later, PATIENCE).await.unwrap();
    assert!(is_due(later).await, "it can still be sent");
    db.notice_sent(notice.id).await.unwrap();
    assert!(!is_due(later).await);
    assert!(!db.claim_notice(notice.id, later).await.unwrap());
}

/// The address and the subject of every notice that waits.
async fn waiting(db: &Db) -> Vec<(String, String)> {
    let notices = db.due_notices(SystemTime::now(), PATIENCE).await.unwrap();
    let one = |notice: DueNotice| (notice.address.expose().to_owned(), notice.subject);
    notices.into_iter().map(one).collect()
}

/// This mail is how the person finds out, and the letter is how whoever looks after the phones
/// reads it once more.
#[tokio::test]
async fn whoever_has_the_mail_hears_that_another_system_can_fetch_the_messages() {
    let (_dir, db) = open().await;
    for extension in ["101", "102"] {
        add(&db, extension).await.unwrap();
    }
    confirm(&db, "101", SAM).await;
    // Nobody has said that this address is theirs.
    change(&db, "102", mail_to(Some("alex@office.example"))).await;
    let hears = connection(&db, "Platform", &["people", "messages"]).await;
    let calls = connection(&db, "Roster", &["people"]).await;
    let caretaker = Caretaker {
        address: address("pat@office.example"),
        url: None,
        zone: TimeZone::UTC,
    };
    let letter = |changed: &Changed| {
        let by = AccountName::parse("alice").unwrap();
        caretaker.changed(&by, IpAddr::V4(Ipv4Addr::LOCALHOST), changed)
    };

    // What is only tried is told to nobody.
    let (by, to_it) = (Caller::admin(), hand("101", Some(hears)));
    let tried = db.try_out(&by, &to_it).await;
    assert!(tried.unwrap().needs_confirmation);
    assert!(waiting(&db).await.is_empty());
    for (extension, to) in [("101", Some(calls)), ("101", None), ("102", Some(hears))] {
        let changed = make(&db, &hand(extension, to)).await.unwrap();
        assert!(waiting(&db).await.is_empty(), "{extension} to {to:?}");
        let text = letter(&changed).text;
        let says = text.contains("where its messages can be heard");
        assert_eq!(says, to == Some(hears), "{extension} to {to:?}: {text}");
    }

    let changed = make(&db, &hand("101", Some(hears))).await.unwrap();
    let subject = "Voicemail for Reception (101) can now be heard in Platform";
    assert_eq!(waiting(&db).await, [(SAM.to_owned(), subject.to_owned())]);
    let text = letter(&changed).text;
    let said = "over to the connection Platform, where its messages can be heard";
    assert!(text.contains(said), "{text}");
    // The same once more changes nothing, and so does taking it back, which nobody has to hear.
    for to in [Some(hears), None] {
        make(&db, &hand("101", to)).await.unwrap();
        assert_eq!(waiting(&db).await.len(), 1, "{to:?}");
    }
}

#[tokio::test]
async fn notices_are_not_kept_for_ever() {
    let (_dir, db) = open().await;
    add(&db, "101").await.unwrap();
    let now = SystemTime::now();
    let count = async || {
        let row = sqlx::query("SELECT count(*) FROM mail_notices");
        let row = row.fetch_one(&db.pool).await.unwrap();
        row.get::<i64, _>(0)
    };
    let take_away = async || {
        confirm(&db, "101", SAM).await;
        change(&db, "101", mail_to(None)).await;
        db.due_notices(now, PATIENCE).await.unwrap().pop().unwrap()
    };
    // Without an answer, as often as that is tried. The last one may still be on its way.
    let notice = take_away().await;
    for _ in 0..PATIENCE.timeouts {
        assert!(db.claim_notice(notice.id, now + MINUTE).await.unwrap());
    }
    db.forget_notices(now, PATIENCE).await.unwrap();
    assert_eq!(count().await, 1);
    db.forget_notices(now + MINUTE, PATIENCE).await.unwrap();
    assert_eq!(count().await, 0);

    take_away().await;
    db.forget_notices(now + 2 * DAY, PATIENCE).await.unwrap();
    assert_eq!(count().await, 1);
    db.forget_notices(now + 4 * DAY, PATIENCE).await.unwrap();
    assert_eq!(count().await, 0);

    let many = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 600) \
                INSERT INTO mail_notices (address, subject, text, created_at) \
                SELECT 'sam@office.example', 'News', 'Text', ? FROM n";
    let many = sqlx::query(many).bind(unix_seconds(now)).execute(&db.pool);
    many.await.unwrap();
    take_away().await;
    assert_eq!(count().await, NOTICES);
}
