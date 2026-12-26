//! What the call engine has written down about minutes that are used up.

use std::time::{Duration, SystemTime};

use link::{Budget, Entry};
use sqlx::Row;

use super::{Db, DbError, from_unix_seconds, unix_seconds};

/// The engine counts the minutes of the last 24 hours.
const WITHIN: Duration = Duration::from_secs(24 * 60 * 60);

/// This is asked for four times a minute, so only among so many of the last entries.
const LOOKED_THROUGH: u32 = 20_000;

/// So much of what may be used up in 24 hours was used up at that time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spent {
    /// Whose minutes they are, as people know it.
    pub whose: Whose,
    pub percent: u8,
    pub at: SystemTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Whose {
    /// Of all calls to the outside together.
    Site,
    Overseas,
    /// Its name.
    Line(String),
    /// Its number.
    Extension(String),
    /// One of our numbers from which calls are passed on to the outside.
    Diversion(String),
}

impl Db {
    /// The most of each within the last 24 hours, with the newest one first. What is gone by now is
    /// left out.
    pub async fn spent_lately(&self, now: SystemTime) -> Result<Vec<Spent>, DbError> {
        let since = now.checked_sub(WITHIN).map_or(0, unix_seconds);
        let rows = sqlx::query(
            "SELECT at, entry FROM journal WHERE store = 'lines' AND at >= ?2 AND place > \
             (SELECT max(place) FROM journal WHERE store = 'lines') - ?1 \
             AND entry LIKE '{\"Spent\"%' ORDER BY place DESC",
        )
        .bind(LOOKED_THROUGH)
        .bind(since.saturating_mul(1_000))
        .fetch_all(&self.pool)
        .await?;
        let mut most: Vec<(Budget, u8, i64)> = Vec::new();
        for row in &rows {
            let at: i64 = row.try_get("at")?;
            let entry: &[u8] = row.try_get("entry")?;
            let Ok(Entry::Spent { what, percent }) = serde_json::from_slice(entry) else {
                continue;
            };
            match most.iter_mut().find(|(known, ..)| *known == what) {
                Some((_, known, _)) => *known = percent.max(*known),
                None => most.push((what, percent, at / 1_000)),
            }
        }
        let mut spent = Vec::new();
        for (what, percent, at) in most {
            if let Some(whose) = self.whose(what).await? {
                let at = from_unix_seconds(at);
                spent.push(Spent { whose, percent, at });
            }
        }
        Ok(spent)
    }

    async fn whose(&self, what: Budget) -> Result<Option<Whose>, DbError> {
        let (sql, id) = match what {
            Budget::Site => return Ok(Some(Whose::Site)),
            Budget::Overseas => return Ok(Some(Whose::Overseas)),
            Budget::Diversion(number) => return Ok(Some(Whose::Diversion(number.to_string()))),
            Budget::Line(line) => ("SELECT name FROM lines WHERE id = ?", line.0.to_string()),
            Budget::Extension(extension) => (
                "SELECT number FROM extensions WHERE id = ?",
                extension.to_string(),
            ),
        };
        let row = sqlx::query(sql).bind(id).fetch_optional(&self.pool).await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let name = row.try_get(0)?;
        Ok(Some(match what {
            Budget::Line(_) => Whose::Line(name),
            _ => Whose::Extension(name),
        }))
    }
}

#[cfg(test)]
mod tests;
