//! What the call engine has written down, as it said it.

use std::time::{Duration, SystemTime};

use ::types::{Caller, JournalId, Timestamp, WayIn};
use link::{Entry, Store};
use sqlx::{Row, SqliteConnection};

use super::{
    Db, DbError,
    audit::{Counted, EmergencyCall, Outcome},
    unix_seconds,
};
use crate::calls::LastEmergency;

/// One entry as it came.
#[derive(Debug, Clone)]
pub struct JournalEntry {
    pub store: Store,
    pub seq: u64,
    pub at: Timestamp,
    /// `Err`: this server cannot read it, so it is kept as it is.
    pub entry: Result<Entry, Box<str>>,
}

/// No entry waits for more than 20 minutes. If the engine says more than this, that makes no sense.
const LONGEST_WAIT: Duration = Duration::from_secs(30 * 60);

/// If a call is further ahead than this, the clock was wrong then or is wrong now.
const CLOCKS_DIFFER: Duration = Duration::from_secs(60);

/// Up to which number everything was saved.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Seen {
    pub calls: u64,
    pub emergency: u64,
    pub lines: u64,
}

impl Seen {
    fn of(&mut self, store: Store) -> &mut u64 {
        match store {
            Store::Calls => &mut self.calls,
            Store::Emergency => &mut self.emergency,
            Store::Lines => &mut self.lines,
        }
    }
}

fn name(store: Store) -> &'static str {
    match store {
        Store::Calls => "calls",
        Store::Emergency => "emergency",
        Store::Lines => "lines",
    }
}

impl Db {
    /// When somebody last tried to call emergency services.
    pub async fn last_emergency(&self) -> Result<LastEmergency, DbError> {
        // The one that came last can be older, if the engine was without its disk for a while.
        let now = unix_seconds(SystemTime::now() + CLOCKS_DIFFER);
        let row = sqlx::query(
            "WITH calls AS \
             (SELECT id, ifnull(called_at, at) AS called FROM audit WHERE kind = 'emergency') \
             SELECT (SELECT called FROM calls ORDER BY id DESC LIMIT 1) AS came_last, \
             (SELECT max(called) FROM calls WHERE called <= ?) AS newest",
        );
        let row = row.bind(now).fetch_one(&self.pool).await?;
        let came_last: Option<i64> = row.try_get("came_last")?;
        let newest: Option<i64> = row.try_get("newest")?;
        Ok(match (came_last, newest) {
            (None, _) => LastEmergency::Never,
            (Some(came_last), Some(newest)) if came_last <= now => {
                let at = Timestamp::from_second(newest);
                LastEmergency::At(at.map_err(|_| DbError::Corrupt("time of a call"))?)
            }
            _ => LastEmergency::WrongClock,
        })
    }

    pub async fn journal_seen(&self, journal: JournalId) -> Result<Seen, DbError> {
        let mut connection = self.pool.acquire().await?;
        seen(&mut connection, journal).await
    }

    /// Saves all of these or none, and says for each store up to where the engine can forget.
    ///
    /// Numbers can be missing, and nobody waits for them. What was saved before is not saved again,
    /// but the engine has to hear it again.
    pub async fn save_journal(
        &self,
        journal: JournalId,
        entries: &[JournalEntry],
    ) -> Result<Vec<(Store, u64)>, DbError> {
        let mut tx = self.begin().await?;
        let mut seen = seen(&mut tx, journal).await?;
        let mut stores = Vec::new();
        for entry in entries {
            if !stores.contains(&entry.store) {
                stores.push(entry.store);
            }
            let last = seen.of(entry.store);
            if entry.seq > *last {
                *last = entry.seq;
                self.save_entry(&mut tx, journal, entry).await?;
            }
        }
        let mut saved = Vec::new();
        for store in stores {
            let last = *seen.of(store);
            sqlx::query(
                "INSERT INTO journal_seen (journal, store, seen, used) \
                 VALUES (?, ?, ?, (SELECT coalesce(max(used), 0) + 1 FROM journal_seen)) \
                 ON CONFLICT (journal, store) \
                 DO UPDATE SET seen = excluded.seen, used = excluded.used",
            )
            .bind(journal.to_string())
            .bind(name(store))
            .bind(number(last)?)
            .execute(&mut *tx)
            .await?;
            saved.push((store, last));
        }
        sqlx::query(
            "DELETE FROM journal_seen WHERE used <= \
             (SELECT used FROM journal_seen ORDER BY used DESC LIMIT 1 OFFSET ?)",
        )
        .bind(self.keep.journals_seen)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(saved)
    }

    async fn save_entry(
        &self,
        connection: &mut SqliteConnection,
        journal: JournalId,
        entry: &JournalEntry,
    ) -> Result<(), DbError> {
        let text = match &entry.entry {
            Ok(entry) => serde_json::to_string(entry).map_err(|_| DbError::Corrupt("entry"))?,
            Err(json) => json.to_string(),
        };
        let row = sqlx::query(
            "INSERT INTO journal (store, place, journal, seq, at, entry) \
             SELECT ?1, coalesce(max(place), 0) + 1, ?2, ?3, ?4, ?5 FROM journal WHERE store = ?1 \
             ON CONFLICT (journal, store, seq) DO NOTHING RETURNING place",
        )
        .bind(name(entry.store))
        .bind(journal.to_string())
        .bind(number(entry.seq)?)
        .bind(entry.at.as_millisecond())
        .bind(text)
        .fetch_optional(&mut *connection)
        .await?;
        let Some(row) = row else {
            // It belongs to a journal that was not used for so long that nobody knows it any more.
            return Ok(());
        };
        let keep = match entry.store {
            Store::Calls | Store::Lines => self.keep.journal,
            Store::Emergency => self.keep.journal_emergencies,
        };
        sqlx::query("DELETE FROM journal WHERE store = ? AND place <= ?")
            .bind(name(entry.store))
            .bind(row.try_get::<i64, _>("place")? - i64::from(keep))
            .execute(&mut *connection)
            .await?;
        self.record_if_emergency(connection, entry).await
    }

    /// Every attempt to reach emergency services is in the audit record too.
    async fn record_if_emergency(
        &self,
        connection: &mut SqliteConnection,
        entry: &JournalEntry,
    ) -> Result<(), DbError> {
        let call = match &entry.entry {
            Ok(Entry::Emergency {
                by,
                address,
                dialled,
                tried,
                connected,
                more,
                more_tried,
                waited,
                ..
            }) => EmergencyCall {
                device: match by {
                    Caller::Device(device) => Some(device),
                    // A name that a stranger has given proves nothing, so the phone of that name
                    // is not the one that called.
                    Caller::Stranger(WayIn::LocalNetwork | WayIn::Tls(_)) | Caller::Trunk(_) => {
                        None
                    }
                },
                address: Some(address.ip()),
                number: Some(dialled.as_str()),
                outcome: match (connected, tried) {
                    (true, _) => Outcome::Connected,
                    (false, Some(_)) => Outcome::Tried,
                    (false, None) => Outcome::Failed,
                },
                counted: Some(Counted {
                    at: called_at(entry.at.into(), *waited),
                    more: *more,
                    more_tried: *more_tried,
                }),
            },
            Err(_) if entry.store == Store::Emergency => EmergencyCall {
                device: None,
                address: None,
                number: None,
                outcome: Outcome::Unknown,
                counted: None,
            },
            _ => return Ok(()),
        };
        self.record_emergency_call(connection, entry.at.into(), call)
            .await
    }
}

/// When the call was, if its entry was written so many seconds later.
fn called_at(written: SystemTime, waited: u32) -> Option<SystemTime> {
    let waited = Duration::from_secs(waited.into());
    let at = written.checked_sub(waited)?;
    (waited <= LONGEST_WAIT && at >= SystemTime::UNIX_EPOCH).then_some(at)
}

async fn seen(connection: &mut SqliteConnection, journal: JournalId) -> Result<Seen, DbError> {
    let mut seen = Seen::default();
    let rows = sqlx::query("SELECT store, seen FROM journal_seen WHERE journal = ?")
        .bind(journal.to_string())
        .fetch_all(connection)
        .await?;
    for row in rows {
        let last = u64::try_from(row.try_get::<i64, _>("seen")?);
        let last = last.map_err(|_| DbError::Corrupt("number of an entry"))?;
        let store: &str = row.try_get("store")?;
        for known in [Store::Calls, Store::Emergency, Store::Lines] {
            if name(known) == store {
                *seen.of(known) = last;
            }
        }
    }
    Ok(seen)
}

/// No engine gets to numbers that do not fit.
fn number(seq: u64) -> Result<i64, DbError> {
    i64::try_from(seq).map_err(|_| DbError::Corrupt("number of an entry"))
}

#[cfg(test)]
mod tests;
