use std::{sync::Arc, time::Duration};

use ::types::NumberKind;
use jiff::tz::TimeZone;
use sqlx::sqlite::SqliteRow;
use tempfile::TempDir;

use super::{super::Proof, *};
use crate::{
    db::{
        Limits, LineError, LineRules, Saved, SecondFactor, What,
        accounts::tests::{signed_in, with_account},
        lines::tests::{called, fields, first, number, stored, why},
    },
    mail::Caretaker,
    signin::vault::Vault,
    types::{MailAddress, PairingCode, new_device_id, new_password},
};

fn desk() -> DeskPhone {
    let username = new_device_id();
    let digest = SipDigest::new(&username, &new_password());
    DeskPhone {
        username,
        digest,
        office: None,
    }
}

fn extension(it: &str, minutes_a_day: Option<Option<u32>>) -> Newcomer {
    Newcomer::Extension {
        number: number(it),
        name: called("Kitchen"),
        desk: Some(desk()),
        minutes_a_day,
    }
}

fn phone(it: &str) -> Newcomer {
    Newcomer::DeskPhone {
        number: number(it),
        desk: desk(),
    }
}

fn code(it: &str) -> Newcomer {
    Newcomer::PairingCode {
        number: number(it),
        code: SecretHash::of(PairingCode::generate().expose()),
        expires_at: SystemTime::now() + Duration::from_secs(600),
    }
}

fn person(it: &str) -> Newcomer {
    Newcomer::Person {
        number: number(it),
        name: called("Kim"),
    }
}

/// An account that is signed in, what it proves with, and the extensions 101 and 102, each with a
/// phone.
async fn office() -> (TempDir, Db, Caller, Proof) {
    let (dir, db, proof) = with_account().await;
    let (by, _) = signed_in(&db).await;
    let rules = LineRules {
        no_mail_without: Vec::new(),
        most_minutes_a_day: Some(5_000),
    };
    let vault = Arc::new(Vault::new([1; 32]));
    let db = db.with_line_rules(rules).with_vault(Some(vault));
    for number in ["101", "102"] {
        assert!(comes(&db, &by, extension(number, None)).await);
    }
    (dir, db, by, proof)
}

/// Makes this change as if somebody had confirmed it.
async fn make(db: &Db, by: &Caller, change: &Change) -> Changed {
    let mut site = db.begin_site_change(by).await.unwrap();
    let given = db.given(by, SystemTime::now());
    let changed = change.make(&mut site.tx, &given).await.unwrap();
    site.commit().await.unwrap();
    changed
}

async fn add_line(db: &Db, by: &Caller) -> Changed {
    make(db, by, &Change::AddLine(Box::new(first()))).await
}

/// Whether they are in without a confirmation. If not, nothing is different from before.
async fn comes(db: &Db, by: &Caller, newcomer: Newcomer) -> bool {
    let before = everything(db).await;
    let refused = db.make_unconfirmed(by, &Change::Newcomer(newcomer)).await;
    let is_in = refused.unwrap().is_none();
    assert_eq!(everything(db).await != before, is_in);
    is_in
}

/// What these changes can touch.
async fn everything(db: &Db) -> Vec<String> {
    let mut all = Vec::new();
    for sql in [
        "SELECT id || number || name || ifnull(minutes_a_day, 'x') FROM extensions ORDER BY id",
        "SELECT username || extension_id FROM devices ORDER BY username",
        "SELECT code_hash || extension_id FROM pairing_codes ORDER BY code_hash",
        "SELECT 'audit' || id FROM audit ORDER BY id",
        "SELECT 'mail' || id FROM mail_notices ORDER BY id",
        "SELECT extension_id || state FROM old_mailboxes ORDER BY extension_id",
    ] {
        let rows = sqlx::query_scalar::<_, String>(sql).fetch_all(&db.pool);
        all.extend(rows.await.unwrap());
    }
    all
}

/// The minutes of its own that this extension has.
async fn minutes(db: &Db, it: &str) -> Option<u32> {
    let extensions = stored(db).await.extensions;
    let found = extensions.iter().find(|its| its.number == number(it));
    found.unwrap().minutes_a_day
}

fn limits(minutes_a_day: u32, extension_minutes_a_day: u32) -> Change {
    Change::Limits(Limits {
        minutes_a_day,
        extension_minutes_a_day,
        allowed: vec![NumberKind::Mobile],
    })
}

async fn newest(db: &Db, table: &str) -> SqliteRow {
    let sql = format!("SELECT * FROM {table} ORDER BY id DESC LIMIT 1");
    sqlx::query(&sql).fetch_one(&db.pool).await.unwrap()
}

#[tokio::test]
async fn before_the_first_line_nobody_has_to_confirm_a_phone() {
    let (_dir, db, by, _) = office().await;
    for newcomer in [
        extension("103", None),
        extension("104", Some(None)),
        extension("105", Some(Some(0))),
        phone("101"),
        code("101"),
        person("101"),
    ] {
        assert!(comes(&db, &by, newcomer.clone()).await, "{newcomer:?}");
    }
    let own = [
        minutes(&db, "103").await,
        minutes(&db, "104").await,
        minutes(&db, "105").await,
    ];
    assert_eq!(own, [None, None, Some(0)]);
    // Whoever names a number means calls to the outside.
    assert!(!comes(&db, &by, extension("106", Some(Some(5)))).await);
    // All but 105 are news with the first line.
    let changed = add_line(&db, &by).await;
    assert_eq!(changed.can_call_outside, Some((4, 5)));
}

#[tokio::test]
async fn with_a_line_a_new_extension_calls_nobody_outside() {
    let (_dir, db, by, _) = office().await;
    add_line(&db, &by).await;
    assert!(comes(&db, &by, extension("103", None)).await);
    assert!(comes(&db, &by, extension("104", Some(Some(0)))).await);
    assert_eq!(minutes(&db, "103").await, Some(0));
    assert_eq!(minutes(&db, "104").await, Some(0));
    assert_eq!(minutes(&db, "102").await, None);
    // So its phones cost nothing.
    for newcomer in [phone("103"), code("103"), person("103")] {
        assert!(comes(&db, &by, newcomer.clone()).await, "{newcomer:?}");
    }
    assert_eq!(minutes(&db, "103").await, Some(0));
    for minutes in [None, Some(1)] {
        assert!(!comes(&db, &by, extension("105", Some(minutes))).await);
    }
}

#[tokio::test]
async fn a_phone_that_can_call_outside_needs_a_confirmation() {
    let (_dir, db, by, _) = office().await;
    add_line(&db, &by).await;
    let newcomers = || [phone("102"), code("102"), person("102")];
    let all = async |is_in: bool| {
        for newcomer in newcomers() {
            assert_eq!(
                comes(&db, &by, newcomer.clone()).await,
                is_in,
                "{newcomer:?}"
            );
        }
    };
    all(false).await;
    // As long as nobody can call, a phone is one of those that everybody hears of later.
    for (none, some) in [
        (limits(0, 200), limits(1_000, 200)),
        (limits(1_000, 0), limits(1_000, 200)),
    ] {
        make(&db, &by, &none).await;
        all(true).await;
        let changed = make(&db, &by, &some).await;
        assert_eq!(changed.can_call_outside.unwrap().0, 2);
        all(false).await;
    }
    // Taking one away is always possible.
    let phone = stored(&db).await.extensions[1].devices[0].username.clone();
    db.delete_device(&by, &phone).await.unwrap();
}

#[tokio::test]
async fn a_mistake_is_said_first() {
    let (_dir, db, by, _) = office().await;
    add_line(&db, &by).await;
    let ask = async |newcomer| {
        let change = Change::Newcomer(newcomer);
        db.make_unconfirmed(&by, &change).await.unwrap_err()
    };
    for newcomer in [phone("999"), code("999"), person("999")] {
        assert!(matches!(ask(newcomer).await, DbError::NotFound));
    }
    let taken = ask(extension("101", Some(None))).await;
    assert!(
        matches!(taken, DbError::Taken(Taken::ByExtension)),
        "{taken:?}"
    );
    let too_many = LineError::TooManyMinutes {
        field: "minutes_a_day",
        most: 5_000,
    };
    let refused = ask(extension("103", Some(Some(5_001)))).await;
    assert_eq!(why(Err::<(), _>(refused)), too_many);

    let missing = vec!["RUSTERISK_WARNING_MAIL"];
    let db = db.clone().with_line_rules(LineRules {
        no_mail_without: missing.clone(),
        most_minutes_a_day: Some(5_000),
    });
    for minutes in [None, Some(5)] {
        let change = Change::Newcomer(extension("103", Some(minutes)));
        let refused = db.make_unconfirmed(&by, &change).await.unwrap_err();
        let expected = LineError::SettingMissing(missing.clone());
        assert_eq!(why(Err::<(), _>(refused)), expected);
    }
    assert!(comes(&db, &by, extension("103", None)).await);
}

#[tokio::test]
async fn whoever_is_confirmed_is_in_the_record_and_in_a_mail() {
    let (_dir, db, by, mut proof) = office().await;
    add_line(&db, &by).await;
    let caretaker = Caretaker {
        address: MailAddress::parse("sam@office.example").unwrap(),
        url: None,
        zone: TimeZone::UTC,
    };
    let new = extension("103", Some(Some(60)));
    let Newcomer::Extension {
        desk: Some(desk), ..
    } = &new
    else {
        unreachable!();
    };
    let of_103 = desk.username.clone();
    let more = r#"[{"from":"0","to":"60","what":"own_minutes_a_day"}]"#;
    let another = phone("102");
    let Newcomer::DeskPhone { desk, .. } = &another else {
        unreachable!();
    };
    let of_102 = desk.username.clone();
    for (step, (newcomer, device, record, words)) in [
        (
            new,
            Some(of_103),
            ("create_extension", "103", Some(more)),
            [
                "An extension was added that can call outside: 103 Kitchen",
                "alice has added the extension 103 Kitchen with a desk phone on ",
                "\n\n- Minutes a day for calls to the outside: 60\n\nIt was confirmed ",
            ],
        ),
        (
            another,
            Some(of_102),
            ("add_desk_phone", "102", None),
            [
                "A phone was added that can call outside: 102 Kitchen",
                "alice has added a desk phone to the extension 102 Kitchen on ",
                " has minutes for calls to the outside.\n\nIt was confirmed ",
            ],
        ),
        (
            code("102"),
            None,
            ("offer_pairing", "102", None),
            [
                "Somebody can pair a phone that can call outside: 102 Kitchen",
                "made a code with which one phone can be paired with the extension 102 Kitchen on ",
                " has minutes for calls to the outside.\n\nIt was confirmed ",
            ],
        ),
        (
            person("102"),
            None,
            ("new_person", "102", None),
            [
                "An extension that can call outside has a new person: 102 Kim",
                "alice has given an extension to a new person: 102 Kim on ",
                " has minutes for calls to the outside.\n\nIt was confirmed ",
            ],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        // Each code works once.
        proof.second = SecondFactor::Totp(101 + i64::try_from(step).unwrap());
        let change = Change::Newcomer(newcomer);
        let asked = db.make_unconfirmed(&by, &change).await.unwrap().unwrap();
        // Nobody has to look for whoever they are just adding.
        assert_eq!(asked.can_call_outside, None);
        let saved = db.save(&by, &change, &proof, Some(&caretaker)).await;
        assert!(matches!(saved, Ok(Saved::Done(None))), "{saved:?}");
        let again = db.save(&by, &change, &proof, Some(&caretaker)).await;
        assert!(matches!(again, Ok(Saved::NotConfirmed)), "{again:?}");

        let entry = newest(&db, "audit").await;
        let text = |name| entry.get::<Option<String>, _>(name);
        let (action, number, changes) = record;
        assert_eq!(text("action").as_deref(), Some(action));
        assert_eq!(text("extension").as_deref(), Some(number));
        assert_eq!(text("changes").as_deref(), changes);
        assert_eq!(text("device"), device.map(|device| device.to_string()));
        // Apart from what anybody with a session can fill the record with.
        assert_eq!(text("kind").as_deref(), Some("line"));
        let mail = newest(&db, "mail_notices").await;
        assert_eq!(mail.get::<i64, _>("about_lines"), 1);
        let [subject, parts @ ..] = words;
        assert_eq!(mail.get::<String, _>("subject"), subject);
        let text: String = mail.get("text");
        for part in parts {
            assert!(text.contains(part), "{part:?} is not in {text}");
        }
    }
    assert_eq!(minutes(&db, "103").await, Some(60));

    // The others are where they have always been, and nobody gets a mail about them.
    let mails = async || {
        let sql = "SELECT count(*) FROM mail_notices";
        let count = sqlx::query_scalar::<_, i64>(sql).fetch_one(&db.pool);
        count.await.unwrap()
    };
    let before = mails().await;
    assert!(comes(&db, &by, extension("104", None)).await);
    let entry = newest(&db, "audit").await;
    assert_eq!(entry.get::<String, _>("kind"), "change");
    assert_eq!(entry.get::<Option<String>, _>("changes"), None);
    assert_eq!(mails().await, before);
}

/// The desk keeps its numbers when it goes to another person, and emergency services call back
/// there as before.
#[tokio::test]
async fn a_new_person_keeps_what_leads_to_the_desk() {
    let (_dir, db, by, _) = office().await;
    add_line(&db, &by).await;
    let leads_there = async || {
        let sql = "SELECT n.goes_to || ' ' || e.number || ' ' || c.number FROM numbers n \
                   JOIN extensions e ON e.id = n.extension_id \
                   JOIN lines l ON l.id = n.line \
                   JOIN extensions c ON c.id = l.callback";
        let rows = sqlx::query_scalar::<_, String>(sql).fetch_all(&db.pool);
        rows.await.unwrap()
    };
    assert_eq!(leads_there().await, ["extension 101 101"]);
    make(&db, &by, &Change::Newcomer(person("101"))).await;
    assert_eq!(leads_there().await, ["extension 101 101"]);
}

/// Somebody can have changed the limits while they were typing the password.
#[tokio::test]
async fn one_that_needs_no_confirmation_any_more_can_still_have_one() {
    let (_dir, db, by, proof) = office().await;
    add_line(&db, &by).await;
    make(&db, &by, &limits(1_000, 0)).await;
    let caretaker = Caretaker {
        address: MailAddress::parse("sam@office.example").unwrap(),
        url: None,
        zone: TimeZone::UTC,
    };
    let change = Change::Newcomer(phone("102"));
    let saved = db.save(&by, &change, &proof, Some(&caretaker)).await;
    assert!(matches!(saved, Ok(Saved::Done(None))), "{saved:?}");
    assert_eq!(
        newest(&db, "audit").await.get::<String, _>("kind"),
        "change"
    );
    let mails = sqlx::query("SELECT * FROM mail_notices").fetch_optional(&db.pool);
    assert!(mails.await.unwrap().is_none());
}

#[tokio::test]
async fn a_new_extension_can_have_minutes_of_its_own() {
    let (_dir, db, by, _) = office().await;
    add_line(&db, &by).await;
    for (it, own, after) in [("103", None, None), ("104", Some(5), Some("5"))] {
        let newcomer = Change::Newcomer(extension(it, Some(own)));
        let changed = make(&db, &by, &newcomer).await;
        assert!(changed.needs_confirmation && changed.has_more_minutes);
        assert_eq!(fields(&changed), [(What::OwnMinutesADay, Some("0"), after)]);
        assert_eq!(changed.extension, Some((it.into(), "Kitchen".into())));
        assert_eq!(minutes(&db, it).await, own);
    }
}
