//! Either side can stop at any moment, and still each entry is saved once.

use ::types::{Caller as Phone, Cause, Dialled, RecordId, WayIn, Where};
use link::{Entry, Store};
use sqlx::{Connection as _, Row, sqlite::SqliteRow};
use tokio::time::sleep;

use super::*;
use crate::fake_engine::Journal;

/// More than what comes at once.
const MANY: i64 = 1_200;

fn call() -> Entry {
    Entry::Ended {
        record: RecordId::parse(&"a".repeat(32)).unwrap(),
        rang: 5,
        talked: 0,
        why: Cause::NoAnswer,
    }
}

fn emergency_call() -> Entry {
    Entry::Emergency {
        record: RecordId::parse(&"b".repeat(32)).unwrap(),
        by: Phone::Stranger(WayIn::LocalNetwork),
        address: Where::Direct([192, 0, 2, 7].into()),
        dialled: Dialled::parse("000").unwrap(),
        office: None,
        tried: None,
        connected: false,
        more: 0,
        more_tried: 0,
        more_connected: 0,
        waited: 0,
    }
}

impl Setup {
    /// What is in this store, in the order in which it was saved.
    async fn rows(&self, store: &str) -> Vec<SqliteRow> {
        let options = SqliteConnectOptions::new().filename(self.dir.path().join("test.db"));
        let mut database = options.connect().await.unwrap();
        let rows = sqlx::query("SELECT * FROM journal WHERE store = ? ORDER BY place").bind(store);
        rows.fetch_all(&mut database).await.unwrap()
    }

    /// The number of each entry, with the last digit of the journal that it is from.
    async fn saved(&self, store: &str) -> Vec<(char, i64)> {
        let rows = self.rows(store).await;
        let rows = rows.iter().map(|row| {
            let journal: &str = row.get("journal");
            (journal.chars().last().unwrap(), row.get("seq"))
        });
        rows.collect()
    }

    async fn until_confirmed(&self) {
        until(|| async { (self.fake.unconfirmed() == 0).then_some(()) }).await;
    }

    /// Another process with the same database takes the place of the server.
    fn start_server_again(&mut self) {
        self.task.abort();
        let again = settings(&self.fake, false);
        (self.engine, self.wakes, self.task) = Engine::start(self.db.clone(), again, QUICK);
    }
}

fn all(numbers: std::ops::RangeInclusive<i64>) -> Vec<(char, i64)> {
    numbers.map(|seq| ('1', seq)).collect()
}

#[tokio::test]
async fn what_the_engine_writes_down_is_saved() {
    let setup = Setup::new().await;
    for _ in 0..MANY {
        setup.fake.writes(Store::Calls, call());
    }
    setup.fake.writes(Store::Emergency, emergency_call());
    setup.fake.writes(Store::Lines, Entry::Started);
    // Nobody waits for a number that never comes.
    setup.fake.skips(Store::Lines, 5);
    setup.fake.writes(Store::Lines, Entry::Started);
    setup.until_confirmed().await;
    assert_eq!(setup.saved("calls").await, all(1..=MANY));
    assert_eq!(setup.saved("emergency").await, [('1', 1)]);
    assert_eq!(setup.saved("lines").await, [('1', 1), ('1', 7)]);
    assert!(setup.engine.saves_journal());
    assert_eq!(setup.fake.hellos(), 1);
}

#[tokio::test]
async fn nothing_is_lost_or_saved_twice_wherever_one_side_stops() {
    let mut setup = Setup::new().await;
    for round in 0..40 {
        for _ in 0..3 {
            setup.fake.writes(Store::Calls, call());
            setup.fake.writes(Store::Emergency, emergency_call());
            setup.fake.writes(Store::Lines, Entry::Started);
        }
        // Between nothing and longer than it takes to save them.
        sleep(Duration::from_micros(round * 400)).await;
        if round % 2 == 0 {
            setup.fake.stop();
            setup.fake.start_again();
        } else {
            setup.start_server_again();
        }
    }
    setup.until_confirmed().await;
    for store in ["calls", "emergency", "lines"] {
        assert_eq!(setup.saved(store).await, all(1..=120), "{store}");
    }
    let (audit, _) = setup.db.audit(None, None, 1_000).await.unwrap();
    let calls = audit.iter().filter(|e| e.action == "emergency_call_failed");
    assert_eq!(calls.count(), 120);
}

#[tokio::test]
async fn what_was_saved_comes_again_if_the_engine_has_not_heard_it() {
    let setup = Setup::new().await;
    setup.fake.goes_wrong(Fault::DiesOfSeen);
    setup.fake.writes(Store::Emergency, emergency_call());
    // The next `Hello` says it.
    setup.until_confirmed().await;
    setup.fake.goes_wrong(Fault::SendsAllAgain);
    setup.fake.stop();
    setup.until_connected(false).await;
    setup.fake.start_again();
    setup.fake.writes(Store::Emergency, emergency_call());
    setup.until_confirmed().await;
    assert_eq!(setup.saved("emergency").await, all(1..=2));
    assert_eq!(setup.db.audit(None, None, 1_000).await.unwrap().0.len(), 3);
}

/// It has a journal of its own for as long as its disk is broken.
#[tokio::test]
async fn an_engine_with_another_disk_begins_again() {
    let setup = Setup::new().await;
    let write = async || {
        setup.fake.writes(Store::Calls, call());
        setup.until_confirmed().await;
    };
    write().await;
    write().await;
    let disk = setup.fake.journal();
    setup.fake.stop();
    setup.until_connected(false).await;
    setup.fake.has_journal(Journal::new(2));
    setup.fake.start_again();
    write().await;
    setup.fake.stop();
    setup.until_connected(false).await;
    setup.fake.has_journal(disk);
    setup.fake.start_again();
    write().await;
    let expected = [('1', 1), ('1', 2), ('2', 1), ('1', 3)];
    assert_eq!(setup.saved("calls").await, expected);
}

/// The engine comes back with the disk of last week, and this server has seen more.
#[tokio::test]
async fn an_engine_with_an_old_disk_takes_another_journal() {
    let setup = Setup::new().await;
    let old = setup.fake.journal();
    setup.fake.writes(Store::Calls, call());
    setup.until_confirmed().await;
    setup.fake.stop();
    setup.until_connected(false).await;
    setup.fake.has_journal(old.clone());
    setup.fake.start_again();
    until(|| async { (setup.fake.journal().id != old.id).then_some(()) }).await;
    setup.fake.writes(Store::Calls, call());
    setup.until_confirmed().await;
    assert_eq!(setup.saved("calls").await, [('1', 1), ('d', 1)]);
}

/// It would come again for ever, and hold up all others.
#[tokio::test]
async fn an_entry_that_only_a_newer_server_can_read_is_kept() {
    let setup = Setup::new().await;
    let new = r#"{"Parked":{"where":"7"}}"#;
    setup.fake.writes_something_new(Store::Calls, new);
    let long = format!("\"{}\"", "x".repeat(10_000));
    setup.fake.writes_something_new(Store::Calls, &long);
    setup.fake.writes(Store::Calls, call());
    // This one it can read, and it would fill the disk all the same.
    let limit = "x".repeat(100_000).into();
    let device = None;
    let too_long = Entry::LimitReached { limit, device };
    setup.fake.writes(Store::Calls, too_long);
    setup.until_confirmed().await;
    assert_eq!(setup.saved("calls").await, all(1..=4));
    let rows = setup.rows("calls").await;
    assert_eq!(rows[0].get::<&str, _>("entry"), new);
    assert_eq!(rows[1].get::<&str, _>("entry"), &long[..2_000]);
    assert_eq!(rows[3].get::<&str, _>("entry").len(), 2_000);
    assert_eq!(setup.fake.hellos(), 1);
}

/// If a later one were saved, the engine would hear that it can forget the one before it as well.
#[tokio::test]
async fn nothing_is_saved_after_an_entry_that_could_not_be() {
    let setup = Setup::new().await;
    setup
        .sql(
            "CREATE TRIGGER no_room BEFORE INSERT ON journal WHEN new.seq = 2 \
             BEGIN SELECT RAISE(ABORT, 'no room'); END",
        )
        .await;
    setup.fake.writes(Store::Calls, call());
    setup.until_confirmed().await;
    setup.fake.writes(Store::Calls, call());
    until(|| async { (!setup.engine.saves_journal()).then_some(()) }).await;
    for _ in 0..3 {
        setup.fake.writes(Store::Calls, call());
        sleep(QUICK.journal_again / 2).await;
    }
    assert_eq!(setup.saved("calls").await, all(1..=1));
    assert_eq!(setup.fake.unconfirmed(), 4);
    assert!(!setup.engine.saves_journal());
    // The newest call to emergency services may be one of those that are not saved.
    let last = async || calls::look(&setup.engine, &setup.db).await.last_emergency;
    assert_eq!(last().await, LastEmergency::Unknown);
    // Phones do not depend on it.
    assert!(setup.add("102").await);

    setup.sql("DROP TRIGGER no_room").await;
    setup.until_confirmed().await;
    assert_eq!(setup.saved("calls").await, all(1..=5));
    assert!(setup.engine.saves_journal());
    assert_eq!(last().await, LastEmergency::Never);
}

/// Or each connection would begin with the same entries, and end for the same reason.
#[tokio::test]
async fn a_new_connection_does_not_end_the_rest_after_a_failure() {
    let timing = EngineTiming {
        journal_again: Duration::from_secs(1),
        ..QUICK
    };
    let setup = Setup::with(timing.clone(), false).await;
    setup.fake.start_again();
    setup
        .sql(
            "CREATE TRIGGER no_room BEFORE INSERT ON journal \
             BEGIN SELECT RAISE(ABORT, 'no room'); END",
        )
        .await;
    let start = Instant::now();
    setup.fake.writes(Store::Calls, call());
    until(|| async { (!setup.engine.saves_journal()).then_some(()) }).await;
    setup.sql("DROP TRIGGER no_room").await;
    setup.fake.stop();
    setup.until_connected(false).await;
    setup.fake.start_again();
    setup.until_confirmed().await;
    assert!(start.elapsed() >= timing.journal_again);
    assert_eq!(setup.saved("calls").await, all(1..=1));
}

/// Its disk is slow, or somebody copies it. Calls and sleeping phones have nothing to do with that.
#[tokio::test]
async fn an_engine_never_thinks_that_a_slow_database_is_a_server_that_is_gone() {
    let patience = Duration::from_secs(1);
    let setup = Setup::new().await;
    setup.fake.has_patience(patience);
    setup.fake.stop();
    setup.until_connected(false).await;
    let held = setup.hold_database().await;
    setup.fake.start_again();
    sleep(patience * 2).await;
    held.close().await.unwrap();
    setup.until_connected(true).await;
    setup.until_nothing_waits().await;
    assert_eq!(setup.fake.silences(), 0);

    // It counts them when it reads them.
    let hellos = 2;
    until(|| async { (setup.fake.hellos() == hellos).then_some(()) }).await;
    for is_entry in [true, false] {
        let held = setup.hold_database().await;
        if is_entry {
            setup.fake.writes(Store::Calls, call());
        } else {
            setup.engine.update();
        }
        sleep(patience * 2).await;
        held.close().await.unwrap();
        setup.until_confirmed().await;
        setup.until_nothing_waits().await;
        assert_eq!((setup.fake.silences(), setup.fake.hellos()), (0, hellos));
    }
}
