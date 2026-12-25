use ::types::{Cause, Dialled, FullNumber, OfficeId, RecordId, TrunkId};
use link::Tried;

use super::*;
use crate::{
    db::{
        audit::Keep,
        tests::{add, open},
        unix_seconds,
    },
    types::{DeviceId, new_device_id},
};

fn journal(n: u32) -> JournalId {
    JournalId::parse(&format!("{n:032x}")).unwrap()
}

fn record() -> RecordId {
    RecordId::parse(&"a".repeat(32)).unwrap()
}

/// A call that rang for so many seconds, so that each one is different.
fn entry(store: Store, seq: u64) -> JournalEntry {
    JournalEntry {
        store,
        seq,
        at: Timestamp::from_millisecond(1_798_065_060_123).unwrap(),
        entry: Ok(Entry::Ended {
            record: record(),
            rang: u32::try_from(seq).unwrap(),
            talked: 0,
            why: Cause::NoAnswer,
        }),
    }
}

const STRANGER: ::types::Caller = ::types::Caller::Stranger(::types::WayIn::LocalNetwork);

fn emergency(seq: u64, by: ::types::Caller, tried: Option<Tried>, connected: bool) -> JournalEntry {
    JournalEntry {
        entry: Ok(Entry::Emergency {
            record: record(),
            by,
            address: ::types::Where::Direct([192, 0, 2, 7].into()),
            dialled: Dialled::parse("112").unwrap(),
            office: Some(OfficeId(1)),
            tried,
            connected,
            more: 0,
            more_tried: 0,
            more_connected: 0,
            waited: 0,
        }),
        ..entry(Store::Emergency, seq)
    }
}

/// The same as if its entry had waited for so many seconds. It speaks for others too.
fn later(mut call: JournalEntry, seconds: u32) -> JournalEntry {
    if let Ok(Entry::Emergency {
        more,
        more_tried,
        more_connected,
        waited,
        ..
    }) = &mut call.entry
    {
        (*more, *more_tried, *more_connected, *waited) = (7, 2, 9, seconds);
    }
    call
}

/// The numbers in this store, in the order in which they were saved.
async fn saved(db: &Db, store: Store) -> Vec<(String, i64)> {
    let rows = sqlx::query("SELECT journal, seq FROM journal WHERE store = ? ORDER BY place")
        .bind(name(store))
        .fetch_all(&db.pool)
        .await
        .unwrap();
    let rows = rows.iter();
    rows.map(|row| (row.get("journal"), row.get("seq")))
        .collect()
}

/// Whoever wants to replace something hears about it, and about nothing else.
#[tokio::test]
async fn the_last_call_to_emergency_services_is_found() {
    let (_dir, db) = open().await;
    let minute = |minute: i64| Timestamp::from_millisecond(minute * 60_000).unwrap();
    let at = |after, entry| JournalEntry {
        at: minute(after),
        ..entry
    };
    let calls = [at(1, entry(Store::Calls, 1))];
    db.save_journal(journal(1), &calls).await.unwrap();
    assert_eq!(db.last_emergency().await.unwrap(), LastEmergency::Never);
    let help = |seq| emergency(seq, STRANGER, None, false);
    let ahead = |seq| JournalEntry {
        at: Timestamp::now() + Duration::from_secs(120),
        ..help(seq)
    };
    db.save_journal(journal(3), &[ahead(1)]).await.unwrap();
    let last = db.last_emergency().await.unwrap();
    assert_eq!(last, LastEmergency::WrongClock);
    let more = [
        at(2, help(1)),
        at(3, help(2)),
        at(4, entry(Store::Calls, 2)),
        // This one was before them.
        at(9, later(help(3), 8 * 60)),
    ];
    db.save_journal(journal(1), &more).await.unwrap();
    let expected = LastEmergency::At(minute(3));
    assert_eq!(db.last_emergency().await.unwrap(), expected);
    // The engine is back with the journal that it had before.
    let older = [at(1, help(1))];
    db.save_journal(journal(2), &older).await.unwrap();
    assert_eq!(db.last_emergency().await.unwrap(), expected);
    // An older call would hide that somebody may have called just now.
    db.save_journal(journal(3), &[ahead(2)]).await.unwrap();
    let last = db.last_emergency().await.unwrap();
    assert_eq!(last, LastEmergency::WrongClock);
}

/// Whoever looks for a call knows when it was, and not when somebody wrote it down.
#[tokio::test]
async fn the_record_says_when_a_call_was_and_how_many_have_no_entry() {
    let (_dir, db) = open().await;
    let waits = [0, 20 * 60, 30 * 60, 30 * 60 + 1, u32::MAX];
    let calls = waits.into_iter().zip(1..);
    let calls = calls.map(|(seconds, seq)| later(emergency(seq, STRANGER, None, false), seconds));
    let calls: Vec<_> = calls.collect();
    db.save_journal(journal(1), &calls).await.unwrap();
    let (mut record, _) = db.audit(None, None, 10).await.unwrap();
    record.reverse();
    let before = record.iter().map(|entry| {
        assert_eq!(unix_seconds(entry.at), 1_798_065_060, "it was written then");
        let call = entry.counted.unwrap();
        assert_eq!(call.more, 7);
        assert_eq!((call.more_tried, call.more_connected), (2, 9));
        call.at.map(|at| 1_798_065_060 - unix_seconds(at))
    });
    let expected = [Some(0), Some(20 * 60), Some(30 * 60), None, None];
    assert_eq!(before.collect::<Vec<_>>(), expected);
    assert_eq!(called_at(SystemTime::UNIX_EPOCH, 1), None);
}

#[tokio::test]
async fn no_more_calls_have_reached_a_line_than_there_were() {
    let (_dir, db) = open().await;
    let mut call = emergency(1, STRANGER, None, false);
    if let Ok(Entry::Emergency {
        more, more_tried, ..
    }) = &mut call.entry
    {
        (*more, *more_tried) = (3, 7);
    }
    db.save_journal(journal(1), &[call]).await.unwrap();
    let (record, _) = db.audit(None, None, 1).await.unwrap();
    let call = record[0].counted.unwrap();
    assert_eq!((call.more, call.more_tried), (3, 3));
}

#[tokio::test]
async fn an_entry_is_saved_once() {
    use Store::{Calls, Lines};
    let (dir, db) = open().await;
    let one = journal(1);
    let some = [entry(Calls, 1), entry(Lines, 1), entry(Calls, 2)];
    let seen = db.save_journal(one, &some).await.unwrap();
    assert_eq!(seen, [(Calls, 2), (Lines, 1)]);
    // Numbers can be missing. What was saved before comes again if the engine has not heard that.
    let more = [entry(Calls, 1), entry(Calls, 2), entry(Calls, 7)];
    assert_eq!(db.save_journal(one, &more).await.unwrap(), [(Calls, 7)]);
    let old = [entry(Calls, 2), entry(Lines, 1)];
    let seen = db.save_journal(one, &old).await.unwrap();
    assert_eq!(seen, [(Calls, 7), (Lines, 1)]);
    db.close().await;

    let db = Db::open(&dir.path().join("test.db")).await.unwrap();
    let expected = Seen {
        calls: 7,
        emergency: 0,
        lines: 1,
    };
    assert_eq!(db.journal_seen(one).await.unwrap(), expected);
    let id = one.to_string();
    let calls = [1, 2, 7].map(|seq| (id.clone(), seq));
    assert_eq!(saved(&db, Calls).await, calls);
    assert_eq!(saved(&db, Lines).await, [(id, 1)]);
    let row = sqlx::query("SELECT at, entry FROM journal WHERE seq = 7");
    let row = row.fetch_one(&db.pool).await.unwrap();
    assert_eq!(row.get::<i64, _>("at"), 1_798_065_060_123);
    let known: Entry = serde_json::from_str(row.get("entry")).unwrap();
    assert_eq!(Ok(known), entry(Calls, 7).entry);
}

/// The engine had a journal of its own while it could not write to its disk.
#[tokio::test]
async fn each_journal_counts_for_itself() {
    use Store::Calls;
    let (_dir, db) = open().await;
    let (disk, run) = (journal(1), journal(2));
    db.save_journal(disk, &[entry(Calls, 5)]).await.unwrap();
    assert_eq!(db.journal_seen(run).await.unwrap(), Seen::default());
    db.save_journal(run, &[entry(Calls, 1)]).await.unwrap();
    assert_eq!(db.journal_seen(disk).await.unwrap().calls, 5);
    let more = [entry(Calls, 5), entry(Calls, 6)];
    assert_eq!(db.save_journal(disk, &more).await.unwrap(), [(Calls, 6)]);
    let (disk, run) = (disk.to_string(), run.to_string());
    let expected = [(disk.clone(), 5), (run, 1), (disk, 6)];
    assert_eq!(saved(&db, Calls).await, expected);
}

/// After many starts without a disk.
#[tokio::test]
async fn a_journal_that_was_forgotten_is_not_saved_twice() {
    use Store::{Calls, Emergency};
    let (_dir, mut db) = open().await;
    db.keep.journals_seen = 3;
    let old = [entry(Calls, 1), emergency(1, STRANGER, None, false)];
    db.save_journal(journal(0), &old).await.unwrap();
    for n in 1..=3 {
        let new = [entry(Calls, 1)];
        db.save_journal(journal(n), &new).await.unwrap();
    }
    assert_eq!(db.journal_seen(journal(0)).await.unwrap(), Seen::default());
    assert_eq!(db.journal_seen(journal(1)).await.unwrap().calls, 1);
    let again = db.save_journal(journal(0), &old).await.unwrap();
    assert_eq!(again, [(Calls, 1), (Emergency, 1)]);
    assert_eq!(saved(&db, Calls).await.len(), 4);
    assert_eq!(saved(&db, Emergency).await.len(), 1);
    let (audit, _) = db.audit(None, None, 10).await.unwrap();
    assert_eq!(audit.len(), 1);
}

#[tokio::test]
async fn a_flood_in_one_store_pushes_nothing_out_of_the_others() {
    use Store::{Calls, Emergency, Lines};
    let (_dir, mut db) = open().await;
    db.keep = Keep {
        journal: 3,
        journal_emergencies: 2,
        ..Keep::default()
    };
    let one = journal(1);
    let (first, id) = ([entry(Lines, 1), entry(Emergency, 1)], one.to_string());
    db.save_journal(one, &first).await.unwrap();
    let flood: Vec<_> = (1..=9).map(|seq| entry(Calls, seq)).collect();
    assert_eq!(db.save_journal(one, &flood).await.unwrap(), [(Calls, 9)]);
    let newest = [7, 8, 9].map(|seq| (id.clone(), seq));
    assert_eq!(saved(&db, Calls).await, newest);
    assert_eq!(saved(&db, Lines).await.len(), 1);
    assert_eq!(saved(&db, Emergency).await.len(), 1);
    let more: Vec<_> = (2..=4).map(|seq| entry(Emergency, seq)).collect();
    db.save_journal(one, &more).await.unwrap();
    let newest = [3, 4].map(|seq| (id.clone(), seq));
    assert_eq!(saved(&db, Emergency).await, newest);
    // What has gone was saved all the same.
    db.save_journal(one, &flood).await.unwrap();
    assert_eq!(saved(&db, Calls).await.len(), 3);
}

/// A full disk, for example.
#[tokio::test]
async fn either_all_of_them_are_saved_or_none() {
    use Store::Calls;
    let (_dir, db) = open().await;
    let one = journal(1);
    let fail = "CREATE TRIGGER fail BEFORE INSERT ON journal WHEN new.seq = 2 \
         BEGIN SELECT RAISE(ABORT, 'no room'); END";
    sqlx::query(fail).execute(&db.pool).await.unwrap();
    let some = [entry(Calls, 1), entry(Calls, 2)];
    assert!(db.save_journal(one, &some).await.is_err());
    assert!(saved(&db, Calls).await.is_empty());
    assert_eq!(db.journal_seen(one).await.unwrap(), Seen::default());
    // The same for a number that no engine gets to.
    let far = JournalEntry {
        seq: u64::MAX,
        ..entry(Calls, 1)
    };
    let some = [entry(Calls, 1), far];
    assert!(db.save_journal(one, &some).await.is_err());
    assert!(saved(&db, Calls).await.is_empty());
}

/// If only one of them were saved, the other would be lost: an entry that comes again is saved, and
/// recorded, only if it is not there yet.
#[tokio::test]
async fn an_emergency_call_and_its_line_in_the_audit_record_are_saved_together() {
    let (_dir, db) = open().await;
    let fail = "CREATE TRIGGER fail BEFORE INSERT ON audit \
         BEGIN SELECT RAISE(ABORT, 'no room'); END";
    sqlx::query(fail).execute(&db.pool).await.unwrap();
    let call = [emergency(1, STRANGER, None, false)];
    assert!(db.save_journal(journal(1), &call).await.is_err());
    assert!(saved(&db, Store::Emergency).await.is_empty());
    assert_eq!(db.journal_seen(journal(1)).await.unwrap(), Seen::default());

    let repair = sqlx::query("DROP TRIGGER fail").execute(&db.pool);
    repair.await.unwrap();
    db.save_journal(journal(1), &call).await.unwrap();
    assert_eq!(saved(&db, Store::Emergency).await.len(), 1);
    let (entries, _) = db.audit(None, None, 20).await.unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].action, "emergency_call_failed");
}

#[tokio::test]
async fn every_attempt_to_reach_emergency_services_is_in_the_audit_record() {
    let (_dir, db) = open().await;
    let phone = add(&db, "101").await.unwrap();
    let removed = new_device_id();
    let by = |device: &DeviceId| ::types::Caller::Device(device.clone());
    let given = ::types::GivenName::new(phone.clone());
    let over_tls = ::types::Caller::Stranger(::types::WayIn::Tls(given));
    let line = Tried {
        trunk: TrunkId(3),
        shown: FullNumber::parse("+61733334444").unwrap(),
    };
    let unreadable = JournalEntry {
        entry: Err("{\"Emergency\":{\"by\":7}}".into()),
        ..entry(Store::Emergency, 5)
    };
    let calls = [
        emergency(1, by(&phone), Some(line.clone()), false),
        emergency(2, by(&phone), Some(line), true),
        emergency(3, by(&removed), None, false),
        emergency(4, STRANGER, None, false),
        unreadable,
        // It gave the name of 101, and nobody proved it.
        emergency(6, over_tls, None, false),
    ];
    db.save_journal(journal(1), &calls).await.unwrap();
    db.save_journal(journal(1), &calls).await.unwrap();
    let (entries, _) = db.audit(None, None, 20).await.unwrap();
    let oldest_first = entries.iter().rev();
    let shown: Vec<_> = oldest_first
        .filter(|entry| entry.action.starts_with("emergency"))
        .map(|entry| {
            let at = entry.at.duration_since(std::time::UNIX_EPOCH).unwrap();
            assert_eq!(at.as_secs(), 1_798_065_060, "when it was, by the engine");
            (
                entry.action.as_str(),
                entry.who_kind.as_str(),
                entry.device.as_deref(),
                entry.extension.as_deref(),
                entry.number.as_deref(),
                entry.address.as_deref(),
            )
        })
        .collect();
    let (phone, removed) = (Some(phone.as_str()), Some(removed.as_str()));
    let (at, number, address) = (Some("101"), Some("112"), Some("192.0.2.7"));
    let failed = "emergency_call_failed";
    let expected = [
        ("emergency_call_tried", "device", phone, at, number, address),
        ("emergency_call", "device", phone, at, number, address),
        (failed, "device", removed, None, number, address),
        (failed, "unknown", None, None, number, address),
        ("emergency_call_unread", "unknown", None, None, None, None),
        (failed, "unknown", None, None, number, address),
    ];
    assert_eq!(shown, expected);
}

/// Whatever is stored there must not keep the call out of the record.
#[tokio::test]
async fn an_emergency_call_from_a_damaged_extension_is_recorded() {
    let (_dir, db) = open().await;
    let phone = add(&db, "101").await.unwrap();
    sqlx::query("UPDATE extensions SET number = CAST(x'ff31' AS TEXT)")
        .execute(&db.pool)
        .await
        .unwrap();
    let call = emergency(1, ::types::Caller::Device(phone), None, false);
    db.save_journal(journal(1), &[call]).await.unwrap();
    let (entries, _) = db.audit(None, None, 1).await.unwrap();
    assert_eq!(entries[0].number.as_deref(), Some("112"));
    assert_eq!(entries[0].extension.as_deref(), Some("\u{fffd}1"));
}
