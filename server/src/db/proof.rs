//! Whether somebody has tried a line as it is now, with a call to a mobile phone.
//!
//! Which address emergency services see, and whether both sides hear each other, only a person can
//! find out. So a line counts as tried only once an administrator has said so, and only if the call
//! engine has written down such a call since the line was changed last.

use std::{
    collections::HashSet,
    time::{Duration, SystemTime},
};

use ::types::{FullNumber, TrunkId};
use link::{Entry, Way};
use sqlx::{Row, SqliteConnection};

use super::{
    Action, DbError,
    changes::{Changed, LineIs},
    lines::{Given, LineError, line},
    unix_seconds,
};

/// How old the call can be.
const RECENT: Duration = Duration::from_secs(24 * 60 * 60);

/// Among so many of the last entries about lines it is looked for. Nobody else can change anything
/// meanwhile, so that must not take long.
const LOOKED_THROUGH: u32 = 20_000;

/// Who has said that a line works as it is, and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proven {
    pub at: SystemTime,
    pub by: String,
}

/// Somebody says that they have tried this line, and that all was right.
pub(super) async fn prove(
    connection: &mut SqliteConnection,
    given: &Given<'_>,
    id: TrunkId,
) -> Result<Changed, DbError> {
    let line = line(connection, id).await?;
    if !has_test_call(connection, id, &line.main_number, given.now).await? {
        return Err(LineError::NoTestCall.into());
    }
    sqlx::query("UPDATE lines SET proven_at = ?, proven_by = ? WHERE id = ?")
        .bind(unix_seconds(given.now))
        .bind(given.name)
        .bind(id.0)
        .execute(connection)
        .await?;
    let mut changed = Changed::of(Action::ProveLine);
    changed.line = Some(LineIs::of(&line));
    Ok(changed)
}

/// Somebody has seen that it was not right after all. That only makes people more careful, so nobody
/// has to confirm it.
pub(super) async fn take_back(
    connection: &mut SqliteConnection,
    id: TrunkId,
) -> Result<Changed, DbError> {
    let line = line(connection, id).await?;
    let mut changed = Changed::of(Action::TakeBackProof);
    changed.needs_confirmation = false;
    if line.proven.is_some() {
        forget(connection, id).await?;
        changed.line = Some(LineIs::of(&line));
    }
    Ok(changed)
}

/// Calls over this line go another way from now on, so what somebody has found out about it does not
/// count any more.
pub(super) async fn is_new_way(
    connection: &mut SqliteConnection,
    id: TrunkId,
    now: SystemTime,
) -> Result<(), DbError> {
    sqlx::query("UPDATE lines SET as_it_is_since = ? WHERE id = ?")
        .bind(unix_seconds(now))
        .bind(id.0)
        .execute(&mut *connection)
        .await?;
    forget(connection, id).await
}

async fn forget(connection: &mut SqliteConnection, id: TrunkId) -> Result<(), DbError> {
    sqlx::query("UPDATE lines SET proven_at = NULL, proven_by = NULL WHERE id = ?")
        .bind(id.0)
        .execute(connection)
        .await?;
    Ok(())
}

/// Whether there was a call that can have shown somebody that the line works as it is: an ordinary
/// one to the outside that shows its main number, was answered, and is over, with sound from the
/// other side.
async fn has_test_call(
    connection: &mut SqliteConnection,
    id: TrunkId,
    main_number: &FullNumber,
    now: SystemTime,
) -> Result<bool, DbError> {
    let row = sqlx::query("SELECT as_it_is_since FROM lines WHERE id = ?")
        .bind(id.0)
        .fetch_one(&mut *connection)
        .await?;
    let since: i64 = row.try_get("as_it_is_since")?;
    // The engine uses the change a moment later, so a call within that second proves nothing.
    let since = since.saturating_add(1);
    let recent = now.checked_sub(RECENT).map_or(0, unix_seconds);
    let rows = sqlx::query(
        "SELECT entry FROM journal WHERE store = 'lines' AND at >= ?2 AND place > \
         (SELECT max(place) FROM journal WHERE store = 'lines') - ?1 ORDER BY place DESC",
    )
    .bind(LOOKED_THROUGH)
    .bind(since.max(recent).saturating_mul(1_000))
    .fetch_all(connection)
    .await?;
    let mut heard = HashSet::new();
    for row in rows {
        // One that this server cannot read proves nothing.
        match serde_json::from_slice(row.try_get("entry")?) {
            Ok(Entry::LineEnded {
                id,
                answered: Some(_),
                heard: true,
                ..
            }) => {
                heard.insert(id);
            }
            Ok(Entry::LineBegan {
                id: call,
                trunk,
                way: Way::Out,
                ours,
                emergency: false,
                ..
            }) if trunk == id && ours == *main_number && heard.contains(&call) => return Ok(true),
            _ => {}
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests;
