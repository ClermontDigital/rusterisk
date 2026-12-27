//! Mails that have to be sent.
//!
//! Every try is written down before it starts, as one that got no answer. So whatever happens
//! after that, nobody gets the same mail again and again.

use std::time::{Duration, SystemTime};

use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};

use super::{
    Db, DbError,
    audit::DAY_SECONDS,
    from_unix_seconds, text, unix_seconds,
    voicemail::{
        JOINED, MESSAGE, MailOptions, Message, MessagePlace, NewLink, PLACE, address_from,
        message_from, name_from, options_from, place_from,
    },
};
use crate::{
    mail::{Letter, Person, heard_elsewhere, moved},
    types::{DisplayName, ExtensionNumber, MailAddress, MessageId},
};

/// What is older than this is no news to anyone.
const TOO_OLD: Duration = Duration::from_secs(3 * 24 * 60 * 60);

/// How many notices can wait, and how many about lines besides them. Every extension can lose its
/// address once.
const NOTICES: i64 = 500;

/// How many mails a day can come from what the engine says.
const MAILS_ABOUT_THE_ENGINE: i64 = 5;

/// How often a mail is tried.
#[derive(Debug, Clone, Copy)]
pub struct Patience {
    pub tries: u32,
    /// How many of those may end without an answer.
    pub timeouts: u32,
    /// No try is further away than this. If it seems so, the clock was wrong.
    pub longest_wait: Duration,
}

/// A mail about a message.
#[derive(Debug, Clone)]
pub struct DueMail {
    pub number: ExtensionNumber,
    pub name: DisplayName,
    pub message: Message,
    pub place: MessagePlace,
    pub to: MailAddress,
    pub options: MailOptions,
    /// How often it was tried.
    pub tries: u32,
    /// How many of those got no answer.
    pub timeouts: u32,
}

/// A mail that is not about a message.
#[derive(Debug, Clone)]
pub struct DueNotice {
    pub id: i64,
    pub address: MailAddress,
    pub subject: String,
    pub text: String,
    pub tries: u32,
}

/// One mail about one or more messages, as it is about to go out.
#[derive(Debug, Clone, Copy)]
pub struct Claim<'a> {
    pub messages: &'a [MessageId],
    pub to: &'a MailAddress,
    pub has_recording: bool,
    pub link: Option<&'a NewLink>,
    /// For the case that there is no answer.
    pub next_try: SystemTime,
}

/// `?1` is the time, and the others are from `Patience`.
const DUE: &str = "tries < ?2 AND timeouts < ?3 AND (coalesce(next_try_at, 0) <= ?1 \
    OR next_try_at > ?1 + ?4)";

impl Db {
    /// What this word was mailed about last to whoever looks after the site, and when.
    pub async fn warned(&self, word: &str) -> Result<Option<(i64, SystemTime)>, DbError> {
        let row = sqlx::query("SELECT about, at FROM warned WHERE word = ?").bind(word);
        let Some(row) = row.fetch_optional(&self.pool).await? else {
            return Ok(None);
        };
        Ok(Some((
            row.try_get("about")?,
            from_unix_seconds(row.try_get("at")?),
        )))
    }

    pub async fn set_warned(&self, word: &str, about: i64, at: SystemTime) -> Result<(), DbError> {
        sqlx::query("REPLACE INTO warned (word, about, at) VALUES (?, ?, ?)")
            .bind(word)
            .bind(about)
            .bind(unix_seconds(at))
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// The next time is something new.
    pub async fn forget_warned(&self, word: &str) -> Result<(), DbError> {
        let gone = sqlx::query("DELETE FROM warned WHERE word = ?").bind(word);
        gone.execute(&self.pool).await?;
        Ok(())
    }

    /// The mails that may be sent now. Those that were tried the least come first, so that none
    /// holds up the others, and then the oldest message.
    pub async fn due_mails(
        &self,
        now: SystemTime,
        patience: Patience,
    ) -> Result<Vec<DueMail>, DbError> {
        let sql = format!(
            "SELECT {MESSAGE}, {PLACE}, v.tries, v.timeouts, e.name AS extension_name, e.mail_to, \
             e.mail_recording, e.mail_link \
             FROM {JOINED} WHERE v.mail = 'waiting' AND v.wanted IS NULL AND {DUE} \
             AND v.left_at > ?5 AND e.voicemail AND e.mail_confirmed AND e.mail_to IS NOT NULL \
             ORDER BY v.tries, v.left_at, v.id"
        );
        let rows = due(&sql, now, patience).fetch_all(&self.pool).await?;
        let due = |row: &SqliteRow| -> Result<DueMail, DbError> {
            let place = place_from(row)?;
            Ok(DueMail {
                number: place.number.clone(),
                name: name_from(row, "extension_name")?,
                message: message_from(row)?,
                place,
                to: address_from(row)?.ok_or(DbError::Corrupt("mail address"))?,
                options: options_from(row)?,
                tries: row.try_get("tries")?,
                timeouts: row.try_get("timeouts")?,
            })
        };
        // One bad row must not keep the others from being sent.
        Ok(rows.iter().filter_map(|row| due(row).ok()).collect())
    }

    /// Writes down that a mail is about to go out, and says which messages it is still for. Only
    /// those may be in it: someone may have deleted a message or changed the settings by now.
    pub async fn claim_mail(&self, claim: Claim<'_>) -> Result<Vec<MessageId>, DbError> {
        let mut tx = self.begin().await?;
        let mut claimed = Vec::new();
        for id in claim.messages {
            let result = sqlx::query(
                "UPDATE voicemail SET tries = tries + 1, timeouts = timeouts + 1, \
                 next_try_at = ?1, link_hash = coalesce(?2, link_hash), \
                 link_expires_at = coalesce(?3, link_expires_at) \
                 WHERE id = ?4 AND mail = 'waiting' AND wanted IS NULL AND extension_id IN \
                 (SELECT id FROM extensions WHERE mail_to = ?5 AND mail_confirmed AND voicemail \
                  AND (mail_link OR ?2 IS NULL) AND (mail_recording OR NOT ?6))",
            )
            .bind(unix_seconds(claim.next_try))
            .bind(claim.link.map(|link| link.key.to_hex()))
            .bind(claim.link.map(|link| unix_seconds(link.expires_at)))
            .bind(id.to_string())
            .bind(claim.to.expose())
            .bind(claim.has_recording)
            .execute(&mut *tx)
            .await?;
            if result.rows_affected() > 0 {
                claimed.push(*id);
            }
        }
        tx.commit().await?;
        Ok(claimed)
    }

    pub async fn mail_sent(
        &self,
        messages: &[MessageId],
        has_recording: bool,
    ) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        for id in messages {
            sqlx::query(
                "UPDATE voicemail SET mail = 'sent', mailed_recording = ?, next_try_at = NULL \
                 WHERE id = ?",
            )
            .bind(has_recording)
            .bind(id.to_string())
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// The mail server has said no, so the mail has certainly not arrived.
    pub async fn mail_refused(
        &self,
        messages: &[MessageId],
        next_try: SystemTime,
    ) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        for id in messages {
            sqlx::query(
                "UPDATE voicemail SET timeouts = max(timeouts - 1, 0), next_try_at = ? \
                 WHERE id = ? AND mail = 'waiting'",
            )
            .bind(unix_seconds(next_try))
            .bind(id.to_string())
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// The same for notices as for mails about messages.
    pub async fn due_notices(
        &self,
        now: SystemTime,
        patience: Patience,
    ) -> Result<Vec<DueNotice>, DbError> {
        let sql = format!(
            "SELECT id, address AS mail_to, subject, text, tries FROM mail_notices \
             WHERE {DUE} AND created_at > ?5 ORDER BY tries, id"
        );
        let rows = due(&sql, now, patience).fetch_all(&self.pool).await?;
        let due = |row: &SqliteRow| -> Result<DueNotice, DbError> {
            Ok(DueNotice {
                id: row.try_get("id")?,
                address: address_from(row)?.ok_or(DbError::Corrupt("mail address"))?,
                subject: row.try_get("subject")?,
                text: row.try_get("text")?,
                tries: row.try_get("tries")?,
            })
        };
        Ok(rows.iter().filter_map(|row| due(row).ok()).collect())
    }

    /// `false` if it is gone.
    pub async fn claim_notice(&self, id: i64, next_try: SystemTime) -> Result<bool, DbError> {
        let result = sqlx::query(
            "UPDATE mail_notices SET tries = tries + 1, timeouts = timeouts + 1, next_try_at = ? \
             WHERE id = ?",
        )
        .bind(unix_seconds(next_try))
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn notice_refused(&self, id: i64, next_try: SystemTime) -> Result<(), DbError> {
        sqlx::query(
            "UPDATE mail_notices SET timeouts = max(timeouts - 1, 0), next_try_at = ? \
             WHERE id = ?",
        )
        .bind(unix_seconds(next_try))
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn notice_sent(&self, id: i64) -> Result<(), DbError> {
        sqlx::query("DELETE FROM mail_notices WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Forgets notices that will not be sent any more. They have addresses in them.
    pub async fn forget_notices(&self, now: SystemTime, patience: Patience) -> Result<(), DbError> {
        sqlx::query(
            "DELETE FROM mail_notices WHERE created_at <= ? \
             OR ((tries >= ? OR timeouts >= ?) AND next_try_at <= ?)",
        )
        .bind(unix_seconds(now - TOO_OLD))
        .bind(patience.tries)
        .bind(patience.timeouts)
        .bind(unix_seconds(now))
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

type Query<'q> = sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments<'q>>;

fn due(sql: &str, now: SystemTime, patience: Patience) -> Query<'_> {
    let longest_wait = i64::try_from(patience.longest_wait.as_secs()).unwrap_or(i64::MAX / 2);
    sqlx::query(sql)
        .bind(unix_seconds(now))
        .bind(patience.tries)
        .bind(patience.timeouts)
        .bind(longest_wait)
        .bind(unix_seconds(now - TOO_OLD))
}

/// Whoever had the mail of this extension until now has to be told, if they had confirmed that it
/// was theirs. If that was not their wish, this is how they find out. Give this the transaction
/// that takes the address away.
pub(super) async fn add_notice(
    connection: &mut SqliteConnection,
    extension: &SqliteRow,
) -> Result<(), DbError> {
    tell_person(connection, extension, moved).await
}

/// Whoever gets the mail of this extension is told that another system can fetch its messages
/// from now on, if they had confirmed that the address was theirs. Give this the transaction that
/// hands the extension over.
pub(super) async fn add_notice_of_system(
    connection: &mut SqliteConnection,
    extension: &SqliteRow,
    system: &DisplayName,
) -> Result<(), DbError> {
    tell_person(connection, extension, |person| {
        heard_elsewhere(person, system)
    })
    .await
}

/// Puts a letter in line for the confirmed address of an extension, if it has one. The row has
/// `number`, `name`, `mail_to` and `mail_confirmed`.
async fn tell_person(
    connection: &mut SqliteConnection,
    extension: &SqliteRow,
    letter: impl FnOnce(Person<'_>) -> Letter,
) -> Result<(), DbError> {
    let confirmed: bool = extension.try_get("mail_confirmed")?;
    let Some(address) = address_from(extension)?.filter(|_| confirmed) else {
        return Ok(());
    };
    // Something damaged there must not keep the change from being made.
    let number = ExtensionNumber::parse(text(extension, "number")?.unwrap_or_default());
    let (Ok(number), Ok(name)) = (number, name_from(extension, "name")) else {
        return Ok(());
    };
    let person = Person {
        name: &name,
        number: &number,
    };
    insert_notice(connection, &address, &letter(person)).await
}

/// Puts a mail in line that is not about a message.
pub(super) async fn insert_notice(
    connection: &mut SqliteConnection,
    to: &MailAddress,
    letter: &Letter,
) -> Result<(), DbError> {
    insert(connection, to, letter, false).await
}

/// The same for a confirmed change to lines and what they need. The others cannot push it out.
pub(super) async fn insert_line_notice(
    connection: &mut SqliteConnection,
    to: &MailAddress,
    letter: &Letter,
) -> Result<(), DbError> {
    insert(connection, to, letter, true).await
}

async fn insert(
    connection: &mut SqliteConnection,
    to: &MailAddress,
    letter: &Letter,
    about_lines: bool,
) -> Result<(), DbError> {
    sqlx::query(
        "INSERT INTO mail_notices (address, subject, text, created_at, about_lines) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(to.expose())
    .bind(&letter.subject)
    .bind(&letter.text)
    .bind(unix_seconds(SystemTime::now()))
    .bind(about_lines)
    .execute(&mut *connection)
    .await?;
    sqlx::query(
        "DELETE FROM mail_notices WHERE about_lines = ?1 AND id NOT IN \
         (SELECT id FROM mail_notices WHERE about_lines = ?1 ORDER BY id DESC LIMIT ?2)",
    )
    .bind(about_lines)
    .bind(NOTICES)
    .execute(connection)
    .await?;
    Ok(())
}

/// The same for what the engine says, which can be something new all the time. Says no if there
/// were enough today, or if another mail would have to go for it.
pub(super) async fn insert_engine_notice(
    connection: &mut SqliteConnection,
    to: &MailAddress,
    letter: &Letter,
) -> Result<bool, DbError> {
    let now = unix_seconds(SystemTime::now());
    sqlx::query("DELETE FROM engine_mails WHERE at NOT BETWEEN ?1 - ?2 AND ?1")
        .bind(now)
        .bind(DAY_SECONDS)
        .execute(&mut *connection)
        .await?;
    let counted = sqlx::query(
        "INSERT INTO engine_mails (at) SELECT ? \
         WHERE (SELECT count(*) FROM engine_mails) < ? \
         AND (SELECT count(*) FROM mail_notices WHERE about_lines = 0) < ?",
    )
    .bind(now)
    .bind(MAILS_ABOUT_THE_ENGINE)
    .bind(NOTICES)
    .execute(&mut *connection)
    .await?;
    let has_room = counted.rows_affected() > 0;
    if has_room {
        insert_notice(connection, to, letter).await?;
    }
    Ok(has_room)
}

#[cfg(test)]
mod tests;
