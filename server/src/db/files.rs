//! Brings what is known about messages in line with the files of the engine, and keeps what the
//! engine still has to do with them.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, SystemTime},
};

use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};

use super::{
    Action, Db, DbError, extension_id_from, text, unix_seconds,
    voicemail::{Wanted, id_from, wanted_from},
};
use crate::types::{CallerNumber, DeviceId, ExtensionId, MessageId};

/// A mailbox has room for 50 heard messages. With more than this, the oldest go.
const HEARD_KEPT: usize = 40;
/// From this many new ones on, those that someone has already received by mail count as heard.
const MANY_NEW: usize = 40;
/// From this many new ones on, the administrator has to know.
pub const NEARLY_FULL: i64 = 45;

/// How much time can have gone by while this service was not running. Only the clock on the wall
/// says how much it was, and that can be wrong.
const LONGEST_BREAK: Duration = Duration::from_secs(24 * 60 * 60);

/// A message as it was found on the disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundMessage {
    pub id: MessageId,
    pub left_at: SystemTime,
    pub seconds: u32,
    pub number: Option<CallerNumber>,
    pub device: Option<DeviceId>,
    pub heard: bool,
}

/// Everything that was found on the disk.
#[derive(Debug, Default)]
pub struct Found {
    /// Without those that have no files at all.
    pub mailboxes: HashMap<ExtensionId, Vec<FoundMessage>>,
    /// Those that could not be read. Nothing is known about their messages.
    pub unknown: HashSet<ExtensionId>,
    /// Messages that are there and could not be read.
    pub unknown_messages: HashSet<MessageId>,
}

/// What came of following the files.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Followed {
    /// There are messages that should be mailed.
    pub is_mail_due: bool,
    /// Messages that are in the mailbox of someone else too. Only the first place counts.
    pub doubles: usize,
    /// Messages that were marked or are gone, although nobody has asked for that.
    pub unasked: usize,
    /// Mailboxes on the disk that belong to nobody here. They go when their time is over.
    pub unknown: usize,
}

/// Something that only the engine can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Task {
    MarkHeard(ExtensionId, MessageId),
    Delete(ExtensionId, MessageId),
    /// Every message of an extension that is no more.
    Erase(ExtensionId),
}

impl Db {
    /// Brings the rows in line with what was found on the disk, and decides what has to change
    /// there. `elapsed` is how much time has really gone by since this was done last, or `None`
    /// if that was before the start of this service.
    pub async fn follow_files(
        &self,
        disk: &Found,
        keep_for: Duration,
        now: SystemTime,
        elapsed: Option<Duration>,
    ) -> Result<Followed, DbError> {
        let mut tx = self.begin().await?;
        let time = Time {
            now,
            steady: steady_clock(&mut tx, now, elapsed).await?,
            keep_for,
        };
        erase_again(&mut tx, disk).await?;
        let unknown = unknown_mailboxes(&mut tx, disk, &time).await?;
        let extensions = sqlx::query(
            "SELECT id, number, \
             (voicemail AND mail_confirmed AND mail_to IS NOT NULL) AS mails FROM extensions",
        )
        .fetch_all(&mut *tx)
        .await?;
        let rows = sqlx::query(
            "SELECT id, extension_id, found_at, heard, wanted, \
             (mail = 'sent' AND mailed_recording) AS received FROM voicemail ORDER BY left_at, id",
        )
        .fetch_all(&mut *tx)
        .await?;
        let mut known: HashMap<&[u8], Vec<Known>> = HashMap::new();
        for row in &rows {
            let of = known.entry(row.try_get("extension_id")?).or_default();
            of.push(Known::read(row)?);
        }
        let mut followed = Followed {
            unknown,
            ..Followed::default()
        };
        for row in &extensions {
            let id: &[u8] = row.try_get("id")?;
            let known = known.remove(id).unwrap_or_default();
            let Some(id) = extension_id_from(row, "id")? else {
                continue;
            };
            if disk.unknown.contains(&id) {
                continue;
            }
            let extension = Extension {
                id: id.to_string(),
                number: String::from_utf8_lossy(row.try_get("number")?).into_owned(),
                mails: row.try_get("mails")?,
            };
            let on_disk = disk.mailboxes.get(&id);
            let on_disk = on_disk.map(Vec::as_slice).unwrap_or_default();
            // What cannot be read is still there.
            let is_there = |known: &Known| {
                (known.message).is_some_and(|message| disk.unknown_messages.contains(&message))
            };
            let known = known.into_iter().filter(|known| !is_there(known)).collect();
            self.follow(&mut tx, &extension, known, on_disk, &time, &mut followed)
                .await?;
        }
        tx.commit().await?;
        Ok(followed)
    }

    async fn follow(
        &self,
        connection: &mut SqliteConnection,
        extension: &Extension,
        known: Vec<Known>,
        on_disk: &[FoundMessage],
        time: &Time,
        followed: &mut Followed,
    ) -> Result<(), DbError> {
        let mut known: HashMap<String, Known> = known
            .into_iter()
            .map(|known| (known.id.clone(), known))
            .collect();
        let mut left: Vec<(&FoundMessage, Known)> = Vec::new();
        for message in on_disk {
            let Some(mut row) = known.remove(&message.id.to_string()) else {
                let mails = extension.mails && !message.heard;
                if insert(connection, extension, message, mails, time).await? {
                    followed.is_mail_due |= mails;
                    left.push((message, Known::new(message, time)));
                } else {
                    followed.doubles += 1;
                }
                continue;
            };
            if row.heard != message.heard || (row.heard && row.wanted == Some(Wanted::Heard)) {
                // With a wish of any kind, it may be the engine that has done what was asked
                // first. Whoever marks a message and then deletes it is quicker than this.
                if row.heard != message.heard && row.wanted.is_none() {
                    followed.unasked += 1;
                }
                sqlx::query(
                    "UPDATE voicemail SET heard = ?1, \
                     wanted = CASE WHEN ?1 AND wanted = 'heard' THEN NULL ELSE wanted END, \
                     mail = CASE WHEN ?1 AND mail = 'waiting' THEN 'none' ELSE mail END \
                     WHERE id = ?2",
                )
                .bind(message.heard)
                .bind(&row.id)
                .execute(&mut *connection)
                .await?;
                row.heard = message.heard;
                row.wanted = row
                    .wanted
                    .filter(|w| !(message.heard && *w == Wanted::Heard));
            }
            left.push((message, row));
        }
        for gone in known.into_values() {
            if gone.wanted != Some(Wanted::Delete) {
                followed.unasked += 1;
            }
            sqlx::query("DELETE FROM voicemail WHERE id = ?")
                .bind(&gone.id)
                .execute(&mut *connection)
                .await?;
        }

        left.sort_by_key(|(message, _)| message.left_at);
        let deleted = to_delete(&left, time);
        let marked = to_mark(&left, time);
        for (wanted, action, rows) in [
            (Wanted::Delete, Action::DeleteVoicemail, deleted),
            (Wanted::Heard, Action::MarkVoicemail, marked),
        ] {
            for id in &rows {
                sqlx::query("UPDATE voicemail SET wanted = ? WHERE id = ?")
                    .bind(wanted.as_str())
                    .bind(id)
                    .execute(&mut *connection)
                    .await?;
            }
            if !rows.is_empty() {
                self.record_here(connection, action, &extension.number, None)
                    .await?;
            }
        }
        Ok(())
    }

    /// What the engine still has to do. Mailboxes that nobody has any more come first, then the
    /// messages, oldest first.
    pub async fn tasks(&self) -> Result<Vec<Task>, DbError> {
        let mut tx = self.pool.begin().await?;
        let erase = "SELECT extension_id FROM old_mailboxes WHERE state = 'erase' \
                     ORDER BY extension_id";
        let erase = sqlx::query(erase).fetch_all(&mut *tx).await?;
        let wanted = sqlx::query(
            "SELECT id, wanted, extension_id FROM voicemail WHERE wanted IS NOT NULL \
             ORDER BY left_at, id",
        )
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        let erase = erase
            .iter()
            .filter_map(|row| Some(Task::Erase(extension_id_from(row, "extension_id").ok()??)));
        // One bad row must not keep the others from being done.
        let wanted = wanted.iter().filter_map(|row| {
            let extension = extension_id_from(row, "extension_id").ok()??;
            let message = id_from(row).ok()?;
            Some(match wanted_from(row).ok()?? {
                Wanted::Heard => Task::MarkHeard(extension, message),
                Wanted::Delete => Task::Delete(extension, message),
            })
        });
        Ok(erase.chain(wanted).collect())
    }

    /// Call this only when the engine has said that all files are gone.
    pub async fn mailbox_erased(&self, extension: ExtensionId) -> Result<(), DbError> {
        sqlx::query(
            "UPDATE old_mailboxes SET state = 'gone' WHERE extension_id = ? AND state = 'erase'",
        )
        .bind(extension.to_string())
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

/// How much time has gone by, as far as that is known. It never goes back, and a clock on the wall
/// that is set to another year moves it on by no more than the time that has really gone by.
async fn steady_clock(
    connection: &mut SqliteConnection,
    now: SystemTime,
    elapsed: Option<Duration>,
) -> Result<i64, DbError> {
    let wall = unix_seconds(now);
    let row = sqlx::query("SELECT seconds, wall FROM steady_clock")
        .fetch_optional(&mut *connection)
        .await?;
    let (seconds, before): (i64, i64) = match row {
        Some(row) => (row.try_get("seconds")?, row.try_get("wall")?),
        None => (0, wall),
    };
    // One more, because parts of a second are lost each time.
    let most = elapsed.unwrap_or(LONGEST_BREAK).as_secs().saturating_add(1);
    let most = i64::try_from(most).unwrap_or(i64::MAX);
    let seconds = seconds.saturating_add(wall.saturating_sub(before).clamp(0, most));
    sqlx::query(
        "INSERT INTO steady_clock (one, seconds, wall) VALUES (1, ?, ?) \
         ON CONFLICT (one) DO UPDATE SET seconds = excluded.seconds, wall = excluded.wall",
    )
    .bind(seconds)
    .bind(wall)
    .execute(connection)
    .await?;
    Ok(seconds)
}

/// A mailbox that was erased is back, for example with a volume from a backup.
async fn erase_again(connection: &mut SqliteConnection, disk: &Found) -> Result<(), DbError> {
    let gone = sqlx::query("SELECT extension_id FROM old_mailboxes WHERE state = 'gone'")
        .fetch_all(&mut *connection)
        .await?;
    for row in &gone {
        let id = extension_id_from(row, "extension_id")?;
        let Some(id) = id.filter(|id| disk.mailboxes.contains_key(id)) else {
            continue;
        };
        sqlx::query("UPDATE old_mailboxes SET state = 'erase' WHERE extension_id = ?")
            .bind(id.to_string())
            .execute(&mut *connection)
            .await?;
    }
    Ok(())
}

/// Folders with messages that belong to nobody here: no extension has that ID, and none ever
/// had it as far as this database knows. That happens when the data is older than the files, or
/// when the files came from somewhere else. Nobody can hear or delete such messages, so they
/// are kept for as long as any message is kept, counted from when they were first found, and are
/// erased then. Not while this is known to be an older copy of the database: the newer one may
/// know whose they are. Says how many there are now.
async fn unknown_mailboxes(
    connection: &mut SqliteConnection,
    disk: &Found,
    time: &Time,
) -> Result<usize, DbError> {
    let known = sqlx::query(
        "SELECT id AS extension_id, NULL AS state FROM extensions \
         UNION ALL SELECT extension_id, state FROM old_mailboxes",
    )
    .fetch_all(&mut *connection)
    .await?;
    let on_disk = |id: &ExtensionId| disk.mailboxes.contains_key(id) || disk.unknown.contains(id);
    let mut ids = HashSet::new();
    for row in &known {
        let Some(id) = extension_id_from(row, "extension_id")? else {
            continue;
        };
        ids.insert(id);
        // What is gone by itself is nobody's worry any more. If it comes back, it is new here.
        if text(row, "state")? == Some("unknown") && !on_disk(&id) {
            sqlx::query("DELETE FROM old_mailboxes WHERE extension_id = ? AND state = 'unknown'")
                .bind(id.to_string())
                .execute(&mut *connection)
                .await?;
        }
    }
    let found = disk.mailboxes.keys().chain(&disk.unknown);
    for id in found.filter(|id| !ids.contains(*id)) {
        sqlx::query(
            "INSERT INTO old_mailboxes (extension_id, state, seen) VALUES (?, 'unknown', ?) \
             ON CONFLICT (extension_id) DO NOTHING",
        )
        .bind(id.to_string())
        .bind(time.steady)
        .execute(&mut *connection)
        .await?;
    }
    // The data that knows them may be back.
    sqlx::query(
        "DELETE FROM old_mailboxes WHERE state = 'unknown' \
         AND extension_id IN (SELECT id FROM extensions)",
    )
    .execute(&mut *connection)
    .await?;
    let keep_for = i64::try_from(time.keep_for.as_secs()).unwrap_or(i64::MAX);
    sqlx::query(
        "UPDATE old_mailboxes SET state = 'erase', seen = NULL \
         WHERE state = 'unknown' AND seen <= ? \
         AND (SELECT older_since FROM site) IS NULL",
    )
    .bind(time.steady.saturating_sub(keep_for))
    .execute(&mut *connection)
    .await?;
    let left = "SELECT COUNT(*) FROM old_mailboxes WHERE state = 'unknown'";
    let left: i64 = sqlx::query_scalar(left).fetch_one(&mut *connection).await?;
    Ok(usize::try_from(left).unwrap_or_default())
}

/// An extension whose messages are being compared.
struct Extension {
    /// As they are stored. They are only used to find rows, and for the record.
    id: String,
    number: String,
    /// Whether new messages are mailed.
    mails: bool,
}

/// What a message is too old by.
struct Time {
    now: SystemTime,
    /// What the steady clock says.
    steady: i64,
    keep_for: Duration,
}

/// What the database knows about a message.
struct Known {
    id: String,
    /// `None` if someone changed the row by hand.
    message: Option<MessageId>,
    found_at: i64,
    heard: bool,
    wanted: Option<Wanted>,
    /// Someone has the recording in their mail.
    received: bool,
}

impl Known {
    fn read(row: &SqliteRow) -> Result<Self, DbError> {
        Ok(Self {
            id: text(row, "id")?.unwrap_or_default().to_owned(),
            message: id_from(row).ok(),
            found_at: row.try_get("found_at")?,
            heard: row.try_get("heard")?,
            wanted: wanted_from(row)?,
            received: row.try_get("received")?,
        })
    }

    fn new(message: &FoundMessage, time: &Time) -> Self {
        Self {
            id: message.id.to_string(),
            message: Some(message.id),
            found_at: time.steady,
            heard: message.heard,
            wanted: None,
            received: false,
        }
    }
}

/// Both clocks have to say so. The one on the wall can jump, and the other one starts when the
/// message is found.
fn is_too_old((message, row): &(&FoundMessage, Known), time: &Time) -> bool {
    let keep_for = i64::try_from(time.keep_for.as_secs()).unwrap_or(i64::MAX);
    message.left_at + time.keep_for <= time.now
        && time.steady.saturating_sub(row.found_at) >= keep_for
}

/// Messages that were kept for long enough, and the oldest heard ones when there would soon be no
/// room for another.
fn to_delete(messages: &[(&FoundMessage, Known)], time: &Time) -> Vec<String> {
    let stays = |(_, row): &&(&FoundMessage, Known)| row.wanted != Some(Wanted::Delete);
    let heard = || {
        let staying = messages.iter().filter(stays);
        staying.filter(|(_, row)| row.heard)
    };
    let surplus = heard().count().saturating_sub(HEARD_KEPT);
    let surplus: HashSet<&str> = heard()
        .take(surplus)
        .map(|(_, row)| row.id.as_str())
        .collect();
    messages
        .iter()
        .filter(stays)
        .filter(|message| is_too_old(message, time) || surplus.contains(message.1.id.as_str()))
        .map(|(_, row)| row.id.clone())
        .collect()
}

/// The oldest new messages that someone has already received by mail, when there are many. A
/// message that nobody received stays new, whatever happens.
fn to_mark(messages: &[(&FoundMessage, Known)], time: &Time) -> Vec<String> {
    let new: Vec<_> = messages
        .iter()
        .filter(|message| {
            !message.1.heard && message.1.wanted.is_none() && !is_too_old(message, time)
        })
        .collect();
    let surplus = (new.len() + 1).saturating_sub(MANY_NEW);
    new.iter()
        .filter(|(_, row)| row.received)
        .take(surplus)
        .map(|(_, row)| row.id.clone())
        .collect()
}

/// `false` if this message is known already, in another mailbox.
async fn insert(
    connection: &mut SqliteConnection,
    extension: &Extension,
    message: &FoundMessage,
    mails: bool,
    time: &Time,
) -> Result<bool, DbError> {
    let result = sqlx::query(
        "INSERT INTO voicemail \
         (id, extension_id, left_at, found_at, seconds, from_number, from_name, heard, mail) \
         VALUES (?, ?, ?, ?, ?, ?, (SELECT e.name FROM devices d \
          JOIN extensions e ON e.id = d.extension_id WHERE d.username = ?), ?, ?) \
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(message.id.to_string())
    .bind(&extension.id)
    .bind(unix_seconds(message.left_at))
    .bind(time.steady)
    .bind(message.seconds)
    .bind(message.number.as_ref().map(CallerNumber::as_str))
    .bind(message.device.as_ref().map(DeviceId::as_str))
    .bind(message.heard)
    .bind(if mails { "waiting" } else { "none" })
    .execute(connection)
    .await?;
    Ok(result.rows_affected() > 0)
}

#[cfg(test)]
mod tests;
