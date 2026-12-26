use jiff::tz::TimeZone;
use sqlx::{Row, sqlite::SqliteRow};
use tempfile::TempDir;

use super::{
    super::{
        NewDevice, SecondFactor,
        accounts::tests::{signed_in, with_account},
        mail::insert_notice,
    },
    *,
};
use crate::types::{
    AreaCode, DisplayName, ExtensionNumber, MailAddress, SecretHash, SipDigest, new_device_id,
    new_password,
};

const HOME: OfficeId = OfficeId(1);

fn to(area_code: &str) -> Change {
    of(HOME, Some(area_code))
}

fn of(office: OfficeId, area_code: Option<&str>) -> Change {
    let area_code = area_code.map(|code| AreaCode::parse(code).unwrap());
    Change::ChangeOffice {
        office,
        to: OfficeChange {
            area_code: Some(area_code),
            networks: None,
        },
    }
}

fn caretaker() -> Caretaker {
    Caretaker {
        address: MailAddress::parse("sam@office.example").unwrap(),
        url: None,
        zone: TimeZone::UTC,
    }
}

/// An account that is signed in, and what it proves with.
async fn setup() -> (TempDir, Db, Caller, Proof) {
    let (dir, db, proof) = with_account().await;
    let (by, _) = signed_in(&db).await;
    (dir, db, by, proof)
}

async fn area_code(db: &Db) -> Option<&'static str> {
    let offices = db.offices().await.unwrap();
    offices[0].area_code.map(AreaCode::as_str)
}

/// Everything in the database, so that nothing can change unseen.
async fn everything(db: &Db) -> Vec<String> {
    let tables = "SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name";
    let tables = sqlx::query(tables).fetch_all(&db.pool).await.unwrap();
    let mut all = Vec::new();
    for table in tables {
        let name: String = table.get("name");
        let columns = format!("SELECT name FROM pragma_table_info('{name}')");
        let columns = sqlx::query(&columns).fetch_all(&db.pool).await.unwrap();
        let columns: Vec<String> = columns.iter().map(|row| row.get("name")).collect();
        let quoted = columns.iter().map(|column| format!("quote(\"{column}\")"));
        let quoted = quoted.collect::<Vec<_>>().join(" || ',' || ");
        let rows = format!("SELECT {quoted} AS line FROM \"{name}\" ORDER BY line");
        let rows = sqlx::query(&rows).fetch_all(&db.pool).await.unwrap();
        let line = |row: &SqliteRow| format!("{name}: {}", row.get::<String, _>("line"));
        all.extend(rows.iter().map(line));
    }
    all
}

async fn count(db: &Db, sql: &'static str) -> i64 {
    let row = sqlx::query(sql).fetch_one(&db.pool).await.unwrap();
    row.get(0)
}

#[tokio::test]
async fn one_that_is_only_tried_leaves_everything_as_it_was() {
    let (_dir, db, by, _) = setup().await;
    let before = everything(&db).await;
    assert!(before.iter().any(|line| line.starts_with("offices: 1,")));
    db.try_out(&by, &to("07")).await.unwrap();
    assert_eq!(everything(&db).await, before);
    let nowhere = of(OfficeId(2), None);
    let tried = db.try_out(&by, &nowhere).await;
    assert!(matches!(tried, Err(DbError::NotFound)), "{tried:?}");
    assert_eq!(everything(&db).await, before);
}

#[tokio::test]
async fn one_that_is_saved_is_in_the_record_and_in_a_mail() {
    let (_dir, db, by, proof) = setup().await;
    let saved = db.save(&by, &to("07"), &proof, Some(&caretaker())).await;
    assert!(matches!(saved, Ok(Saved::Done(_))), "{saved:?}");
    assert_eq!(area_code(&db).await, Some("07"));

    let entry = sqlx::query("SELECT * FROM audit WHERE kind = 'line'");
    let entry = entry.fetch_one(&db.pool).await.unwrap();
    let text = |name| entry.get::<Option<String>, _>(name).unwrap_or_default();
    assert_eq!(
        ["action", "who_name", "address", "office", "changes"].map(text),
        [
            "change_office",
            "alice",
            "127.0.0.1",
            "Office",
            r#"[{"from":null,"to":"07","what":"area_code"}]"#
        ]
    );
    assert_eq!(entry.get::<i64, _>("office_id"), 1);

    let mail = sqlx::query("SELECT * FROM mail_notices").fetch_one(&db.pool);
    let mail = mail.await.unwrap();
    assert_eq!(mail.get::<String, _>("address"), "sam@office.example");
    assert_eq!(mail.get::<i64, _>("about_lines"), 1);
    let text: String = mail.get("text");
    for part in [
        "The account alice has changed the office Office on ",
        " from the address 127.0.0.1.",
        "\n- Area code: 07. Before: not set\n",
        "\"rusterisk-server reset-account alice\"",
    ] {
        assert!(text.contains(part), "{part:?} is not in {text}");
    }
}

/// Nobody has to hear about a change that is none.
#[tokio::test]
async fn one_that_changes_nothing_is_no_news() {
    let (_dir, db, by, proof) = setup().await;
    let change = of(HOME, None);
    let saved = db.save(&by, &change, &proof, Some(&caretaker())).await;
    assert!(matches!(saved, Ok(Saved::Done(_))), "{saved:?}");
    assert_eq!(count(&db, "SELECT count(*) FROM mail_notices").await, 0);
    let entries = "SELECT count(*) FROM audit WHERE kind = 'line'";
    assert_eq!(count(&db, entries).await, 0);
    // The code was used all the same, or it could be tried for as long as it is good.
    let again = db.save(&by, &to("07"), &proof, None).await;
    assert!(matches!(again, Ok(Saved::NotConfirmed)), "{again:?}");
}

#[tokio::test]
async fn one_proof_is_good_for_one_change() {
    let (_dir, db, by, proof) = setup().await;
    let (first, second) = (to("07"), to("03"));
    let both = tokio::join!(
        db.save(&by, &first, &proof, None),
        db.save(&by, &second, &proof, None),
    );
    let is_done = |saved: &Result<Saved, DbError>| match saved {
        Ok(Saved::Done(_)) => true,
        Ok(Saved::NotConfirmed) => false,
        other => panic!("{other:?}"),
    };
    let done = [is_done(&both.0), is_done(&both.1)];
    let expected = match done {
        [true, false] => "07",
        [false, true] => "03",
        other => panic!("{other:?}"),
    };
    assert_eq!(area_code(&db).await, Some(expected));
}

/// The change comes after the proof, so a mistake in it says nothing about one that is wrong.
#[tokio::test]
async fn one_that_cannot_be_made_any_more_costs_no_proof() {
    let (_dir, db, by, proof) = setup().await;
    let recovery = Proof {
        second: SecondFactor::RecoveryCode(SecretHash::of("recovery")),
        ..proof.clone()
    };
    let wrong = Proof {
        password_hash: "another".into(),
        ..proof.clone()
    };
    sqlx::query("UPDATE sessions SET wrong_confirmations = 3")
        .execute(&db.pool)
        .await
        .unwrap();
    let before = everything(&db).await;
    let nowhere = of(OfficeId(2), None);
    for proof in [&proof, &recovery] {
        let saved = db.save(&by, &nowhere, proof, Some(&caretaker())).await;
        let is_refused = matches!(saved, Ok(Saved::Refused(DbError::NotFound)));
        assert!(is_refused, "{saved:?}");
        assert_eq!(everything(&db).await, before);
    }
    let saved = db.save(&by, &nowhere, &wrong, None).await;
    assert!(matches!(saved, Ok(Saved::NotConfirmed)), "{saved:?}");
    for proof in [&proof, &recovery] {
        let saved = db.save(&by, &to("07"), proof, None).await;
        assert!(matches!(saved, Ok(Saved::Done(_))), "{saved:?}");
    }
    let wrong = "SELECT wrong_confirmations FROM sessions";
    assert_eq!(count(&db, wrong).await, 0);
}

#[tokio::test]
async fn whoever_is_signed_out_meanwhile_changes_nothing() {
    let (_dir, db, by, proof) = setup().await;
    let without_session = Caller {
        session: None,
        ..by.clone()
    };
    let saved = db.save(&without_session, &to("07"), &proof, None).await;
    assert!(matches!(saved, Ok(Saved::NotConfirmed)), "{saved:?}");
    let session = by.session.clone().unwrap();
    assert!(!db.count_wrong_confirmation(&session).await.unwrap());
    sqlx::query("DELETE FROM sessions")
        .execute(&db.pool)
        .await
        .unwrap();
    let saved = db.save(&by, &to("07"), &proof, None).await;
    assert!(matches!(saved, Ok(Saved::NotConfirmed)), "{saved:?}");
    // Whoever is told so has to sign in again, and not to try another code.
    assert!(db.count_wrong_confirmation(&session).await.unwrap());
    assert_eq!(area_code(&db).await, None);
}

/// Somebody with a session and without the password can change many names.
#[tokio::test]
async fn nothing_else_pushes_a_confirmed_change_out_of_the_record_or_the_mail() {
    let (_dir, mut db, by, proof) = setup().await;
    db.keep.changes = 2;
    let caretaker = caretaker();
    let saved = db.save(&by, &to("07"), &proof, Some(&caretaker)).await;
    assert!(matches!(saved, Ok(Saved::Done(_))), "{saved:?}");
    for number in 101..=110 {
        let number = ExtensionNumber::parse(&number.to_string()).unwrap();
        let name = DisplayName::parse("Reception").unwrap();
        let username = new_device_id();
        let desk = NewDevice {
            username: &username,
            digest: &SipDigest::new(&username, &new_password()),
        };
        let added = db.create_extension(&by, &number, &name, desk);
        added.await.unwrap();
    }
    assert_eq!(
        count(&db, "SELECT count(*) FROM audit WHERE kind = 'line'").await,
        1
    );
    let letter = caretaker.journal_fails();
    let mut tx = db.begin().await.unwrap();
    for _ in 0..501 {
        let kept = insert_notice(&mut tx, &caretaker.address, &letter);
        kept.await.unwrap();
    }
    tx.commit().await.unwrap();
    let about_lines = "SELECT count(*) FROM mail_notices WHERE about_lines = 1";
    assert_eq!(count(&db, about_lines).await, 1);
    let others = "SELECT count(*) FROM mail_notices WHERE about_lines = 0";
    assert_eq!(count(&db, others).await, 500);
}

#[test]
fn only_a_mistake_in_the_change_gives_the_proof_back() {
    let broken = link::Broken {
        row: "office 1".into(),
        rule: "It has no name.".into(),
    };
    assert!(DbError::BreaksRule(broken).is_about_the_change());
    assert!(DbError::NotFound.is_about_the_change());
    for error in [DbError::NotLetIn, DbError::Held, DbError::LastRevision] {
        assert!(!error.is_about_the_change(), "{error}");
    }
}
