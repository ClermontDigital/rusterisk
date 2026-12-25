use std::time::UNIX_EPOCH;

use ::types::{ExtensionId, FullNumber, JournalId, Timestamp, TrunkId};
use link::Store;

use super::*;
use crate::db::{
    Change, JournalEntry,
    lines::tests::{add_new, another, first, make, with_two},
};

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_800_000_000 + seconds)
}

/// Saves that so much of this was used up at that second.
async fn save(db: &Db, seq: u64, second: u64, what: Budget, percent: u8) {
    let entry = JournalEntry {
        store: Store::Lines,
        seq,
        at: Timestamp::try_from(at(second)).unwrap(),
        entry: Ok(Entry::Spent { what, percent }),
    };
    let journal = JournalId::parse(&"a".repeat(32)).unwrap();
    db.save_journal(journal, &[entry]).await.unwrap();
}

async fn extension(db: &Db, number: &str) -> ExtensionId {
    let row = sqlx::query("SELECT id FROM extensions WHERE number = ?").bind(number);
    let row = row.fetch_one(&db.pool).await.unwrap();
    ExtensionId::parse(row.get(0)).unwrap()
}

#[tokio::test]
async fn the_most_of_each_within_a_day_is_named_as_people_know_it() {
    let (_dir, db) = with_two().await;
    assert_eq!(db.spent_lately(at(0)).await.unwrap(), []);

    let line = add_new(&db, first()).await.unwrap().id;
    let gone = add_new(&db, another("Sales", "07 5550 0002")).await;
    let gone = gone.unwrap().id;
    let number = FullNumber::parse("+61755501234").unwrap();
    let kitchen = Budget::Extension(extension(&db, "102").await);
    save(&db, 1, 10, Budget::Site, 120).await;
    save(&db, 2, 20, Budget::Line(line), 80).await;
    save(&db, 3, 30, Budget::Line(gone), 80).await;
    save(&db, 4, 40, Budget::Line(line), 100).await;
    save(&db, 5, 50, Budget::Diversion(number), 100).await;
    save(&db, 6, 60, Budget::Overseas, 80).await;
    save(&db, 7, 70, kitchen, 80).await;
    // After it was used less, it can get there once more. The most of the day counts.
    save(&db, 8, 80, Budget::Line(line), 80).await;
    let remove = Change::RemoveLine {
        line: gone,
        with_numbers: true,
        without_emergency: true,
    };
    make(&db, &remove).await.unwrap();

    let spent = |whose, percent, second| Spent {
        whose,
        percent,
        at: at(second),
    };
    let expected = [
        spent(Whose::Line("Reception".into()), 100, 80),
        spent(Whose::Extension("102".into()), 80, 70),
        spent(Whose::Overseas, 80, 60),
        spent(Whose::Diversion("+61755501234".into()), 100, 50),
        spent(Whose::Site, 120, 10),
    ];
    let day = 24 * 60 * 60;
    assert_eq!(db.spent_lately(at(day + 10)).await.unwrap(), expected);
    // The one from the 10th second is older than a day now.
    assert_eq!(db.spent_lately(at(day + 11)).await.unwrap(), expected[..4]);
    assert_eq!(db.spent_lately(at(day + 81)).await.unwrap(), []);
}

/// One that a newer engine has written hides none of the others.
#[tokio::test]
async fn what_cannot_be_read_is_left_out() {
    let (_dir, db) = with_two().await;
    save(&db, 1, 10, Budget::Line(TrunkId(7)), 80).await;
    save(&db, 2, 20, Budget::Site, 80).await;
    let entry = JournalEntry {
        store: Store::Lines,
        seq: 3,
        at: Timestamp::try_from(at(30)).unwrap(),
        entry: Err(r#"{"Spent":{"what":"Moon","percent":80}}"#.into()),
    };
    let journal = JournalId::parse(&"a".repeat(32)).unwrap();
    db.save_journal(journal, &[entry]).await.unwrap();
    let spent = db.spent_lately(at(40)).await.unwrap();
    assert_eq!(spent.len(), 1, "{spent:?}");
    assert_eq!(spent[0].whose, Whose::Site);
}
