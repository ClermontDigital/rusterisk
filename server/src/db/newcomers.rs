//! New extensions, phones and people. None of them needs a confirmation, unless somebody can call
//! people outside then.

use std::time::SystemTime;

use ::types::OfficeId;
use sqlx::{Row, SqliteConnection};

use super::{
    Action, DbError, NewDevice, Taken, add_device, already_exists,
    browsers::allow_browser,
    changes::{Changed, What},
    connections::may_give,
    found,
    groups::no_group_has,
    lines::Given,
    mail::add_notice,
    offices::stands_in,
    outside::{Callers, Outside, change_outside},
    unix_seconds,
    voicemail::erase_mailbox_of,
};
#[cfg(test)]
use super::{Caller, Change, Db};
use crate::types::{
    DeviceId, DisplayName, ExtensionNumber, SecretHash, SipDigest, new_extension_id,
};

/// Whoever gets a phone, or an extension.
#[derive(Debug, Clone)]
pub enum Newcomer {
    /// An extension, with one desk phone or with no phone at all. The connection of another
    /// system gets only one without, and only with a number that it can give out.
    Extension {
        number: ExtensionNumber,
        name: DisplayName,
        desk: Option<DeskPhone>,
        /// For how many minutes it can call outside, if somebody has said so. Without a word it
        /// calls nobody there once the site has limits for that.
        minutes_a_day: Option<Option<u32>>,
    },
    DeskPhone {
        number: ExtensionNumber,
        desk: DeskPhone,
    },
    /// For one phone, which nobody knows yet.
    PairingCode {
        number: ExtensionNumber,
        code: SecretHash,
        expires_at: SystemTime,
    },
    /// Gives the number to someone else, who is an extension of their own to the engine. Everything
    /// that belonged to the person before goes, and the desk phones stay.
    Person {
        number: ExtensionNumber,
        name: DisplayName,
    },
    /// A page in a browser, with which this person calls. If they have one, nothing changes.
    Browser {
        number: ExtensionNumber,
        /// Of a new one.
        username: DeviceId,
    },
}

#[derive(Debug, Clone)]
pub struct DeskPhone {
    pub username: DeviceId,
    pub digest: SipDigest,
    /// Where it stands, if somebody has said it.
    pub office: Option<OfficeId>,
}

impl DeskPhone {
    async fn come(
        &self,
        connection: &mut SqliteConnection,
        extension_id: &str,
        changed: &mut Changed,
    ) -> Result<(), DbError> {
        let device = NewDevice {
            username: &self.username,
            digest: &self.digest,
        };
        add_device(connection, extension_id, &device, None).await?;
        if let Some(office) = self.office {
            let name = stands_in(connection, &self.username, office).await?;
            changed.note(What::Office, None, Some(name));
        }
        changed.device = Some(self.username.clone());
        Ok(())
    }
}

/// The extension that somebody is new to.
struct Known {
    id: String,
    name: String,
}

impl Known {
    /// For the connection of another system, there are only its own.
    async fn read(
        connection: &mut SqliteConnection,
        given: &Given<'_>,
        number: &ExtensionNumber,
    ) -> Result<Self, DbError> {
        let row = sqlx::query("SELECT id, name, connection FROM extensions WHERE number = ?")
            .bind(number.as_str())
            .fetch_optional(connection)
            .await?
            .ok_or(DbError::NotFound)?;
        if !given.may_touch(row.try_get("connection")?) {
            return Err(DbError::NotFound);
        }
        Ok(Self {
            id: row.try_get("id")?,
            name: String::from_utf8_lossy(row.try_get("name")?).into_owned(),
        })
    }
}

impl Newcomer {
    pub(super) async fn come(
        &self,
        connection: &mut SqliteConnection,
        given: &Given<'_>,
    ) -> Result<Changed, DbError> {
        let mut changed = self.come_alone(connection, given).await?;
        // An administrator has confirmed the connection, and each extension that it was given.
        if given.connection.is_some() {
            changed.needs_confirmation = false;
        }
        Ok(changed)
    }

    async fn come_alone(
        &self,
        connection: &mut SqliteConnection,
        given: &Given<'_>,
    ) -> Result<Changed, DbError> {
        match self {
            Self::Extension {
                number,
                name,
                desk,
                minutes_a_day,
            } => {
                let new = (number, name, desk.as_ref());
                add_extension(connection, given, new, *minutes_a_day).await
            }
            Self::DeskPhone { number, desk } => {
                let Known { id, name } = Known::read(connection, given, number).await?;
                let mut changed = Changed::of(Action::AddDeskPhone);
                desk.come(connection, &id, &mut changed).await?;
                about(connection, changed, number, &id, name).await
            }
            Self::PairingCode {
                number,
                code,
                expires_at,
            } => {
                let Known { id, name } = Known::read(connection, given, number).await?;
                offer(connection, given, &id, code, *expires_at).await?;
                let changed = Changed::of(Action::OfferPairing);
                about(connection, changed, number, &id, name).await
            }
            Self::Person { number, name } => {
                // For the connection of another system, there are only its own.
                Known::read(connection, given, number).await?;
                let id = new_person(connection, number, name).await?;
                let changed = Changed::of(Action::NewPerson);
                about(connection, changed, number, &id, name.to_string()).await
            }
            Self::Browser { number, username } => {
                let Known { id, name } = Known::read(connection, given, number).await?;
                let mut changed = Changed::of(Action::AllowBrowser);
                if !allow_browser(connection, given, &id, username).await? {
                    // Nothing to confirm, and nothing to record.
                    changed.needs_confirmation = false;
                    changed.is_the_same = true;
                    return Ok(changed);
                }
                changed.device = Some(username.clone());
                about(connection, changed, number, &id, name).await
            }
        }
    }
}

/// Somebody has to confirm it if this extension can call people outside.
async fn about(
    connection: &mut SqliteConnection,
    changed: Changed,
    number: &ExtensionNumber,
    id: &str,
    name: String,
) -> Result<Changed, DbError> {
    let callers = Callers::read(connection).await?;
    Ok(Changed {
        extension: Some((number.to_string(), name)),
        needs_confirmation: callers.has(id),
        ..changed
    })
}

async fn add_extension(
    connection: &mut SqliteConnection,
    given: &Given<'_>,
    (number, name, desk): (&ExtensionNumber, &DisplayName, Option<&DeskPhone>),
    minutes_a_day: Option<Option<u32>>,
) -> Result<Changed, DbError> {
    let id = new_extension_id().to_string();
    // The connection of another system makes only its own, with the numbers that it was given.
    let owner = match (given.connection, desk) {
        (Some(owner), None) => {
            may_give(connection, owner, number).await?;
            Some(owner.0)
        }
        (Some(_), Some(_)) => return Err(DbError::NotLetIn),
        (None, _) => None,
    };
    no_group_has(connection, number, None).await?;
    // Without minutes of its own it would have what everybody has. That is right for one that
    // the office has made before its first line, and never for one of another system.
    let added = sqlx::query(
        "INSERT INTO extensions (id, number, name, voicemail, created_at, connection, \
         minutes_a_day) \
         VALUES (?1, ?2, ?3, 1, ?4, ?5, \
                 CASE WHEN ?5 IS NOT NULL OR EXISTS (SELECT 1 FROM limits) THEN 0 END)",
    )
    .bind(&id)
    .bind(number.as_str())
    .bind(name.as_str())
    .bind(unix_seconds(given.now))
    .bind(owner)
    .execute(&mut *connection)
    .await;
    added.map_err(|error| match already_exists(error) {
        DbError::AlreadyExists => DbError::Taken(Taken::ByExtension),
        other => other,
    })?;
    let mut changed = match minutes_a_day {
        Some(minutes_a_day) => {
            let to = Outside {
                shows: None,
                minutes_a_day,
            };
            change_outside(connection, given, number, &to).await?
        }
        None => Changed::of(Action::CreateExtension),
    };
    changed.action = Action::CreateExtension;
    changed.extension = Some((number.to_string(), name.to_string()));
    if let Some(desk) = desk {
        desk.come(connection, &id, &mut changed).await?;
    }
    changed.needs_confirmation = changed.has_more_minutes;
    Ok(changed)
}

async fn offer(
    connection: &mut SqliteConnection,
    given: &Given<'_>,
    extension_id: &str,
    code: &SecretHash,
    expires_at: SystemTime,
) -> Result<(), DbError> {
    sqlx::query("DELETE FROM pairing_codes WHERE expires_at <= ?")
        .bind(unix_seconds(given.now))
        .execute(&mut *connection)
        .await?;
    sqlx::query(
        "INSERT INTO pairing_codes (code_hash, extension_id, expires_at, session) \
         VALUES (?, ?, ?, ?)",
    )
    .bind(code.to_hex())
    .bind(extension_id)
    .bind(unix_seconds(expires_at))
    .bind(given.session.map(SecretHash::to_hex))
    .execute(connection)
    .await?;
    Ok(())
}

/// Gives the ID of the extension from now on.
async fn new_person(
    connection: &mut SqliteConnection,
    number: &ExtensionNumber,
    name: &DisplayName,
) -> Result<String, DbError> {
    let row = sqlx::query(
        "SELECT id, number, name, mail_to, mail_confirmed FROM extensions WHERE number = ?",
    )
    .bind(number.as_str())
    .fetch_optional(&mut *connection)
    .await?
    .ok_or(DbError::NotFound)?;
    let id: &str = row.try_get("id")?;
    erase_mailbox_of(connection, number).await?;
    add_notice(connection, &row).await?;
    for sql in [
        "DELETE FROM voicemail WHERE extension_id = ?",
        "DELETE FROM devices WHERE extension_id = ? AND kind = 'mobile'",
        "DELETE FROM browsers WHERE extension_id = ?",
        "DELETE FROM pairing_codes WHERE extension_id = ?",
    ] {
        sqlx::query(sql).bind(id).execute(&mut *connection).await?;
    }
    let new = new_extension_id().to_string();
    let result = sqlx::query(
        "UPDATE extensions SET id = ?, name = ?, mail_to = NULL, mail_confirmed = 0, \
         mail_key_hash = NULL, mail_key_expires_at = NULL, mail_recording = 0, mail_link = 1 \
         WHERE id = ?",
    )
    .bind(&new)
    .bind(name.as_str())
    .bind(id)
    .execute(connection)
    .await?;
    found(result.rows_affected())?;
    Ok(new)
}

/// As tests ask for them.
#[cfg(test)]
impl Db {
    async fn let_in(&self, by: &Caller, newcomer: Newcomer) -> Result<(), DbError> {
        let change = Change::Newcomer(newcomer);
        let refused = self.make_unconfirmed(by, &change).await?;
        assert!(refused.is_none(), "{refused:?} needs a confirmation");
        Ok(())
    }

    pub async fn create_extension(
        &self,
        by: &Caller,
        number: &ExtensionNumber,
        name: &DisplayName,
        desk: NewDevice<'_>,
    ) -> Result<(), DbError> {
        let new = Newcomer::Extension {
            number: number.clone(),
            name: name.clone(),
            desk: Some(desk.into()),
            minutes_a_day: None,
        };
        self.let_in(by, new).await
    }

    pub async fn add_desk_phone(
        &self,
        by: &Caller,
        number: &ExtensionNumber,
        desk: NewDevice<'_>,
    ) -> Result<(), DbError> {
        let (number, desk) = (number.clone(), desk.into());
        self.let_in(by, Newcomer::DeskPhone { number, desk }).await
    }

    pub async fn create_pairing_code(
        &self,
        by: &Caller,
        number: &ExtensionNumber,
        code: &SecretHash,
        expires_at: SystemTime,
    ) -> Result<(), DbError> {
        let new = Newcomer::PairingCode {
            number: number.clone(),
            code: code.clone(),
            expires_at,
        };
        self.let_in(by, new).await
    }

    pub async fn new_person(
        &self,
        by: &Caller,
        number: &ExtensionNumber,
        name: &DisplayName,
    ) -> Result<(), DbError> {
        let (number, name) = (number.clone(), name.clone());
        self.let_in(by, Newcomer::Person { number, name }).await
    }
}

#[cfg(test)]
impl From<NewDevice<'_>> for DeskPhone {
    fn from(device: NewDevice<'_>) -> Self {
        Self {
            username: device.username.clone(),
            digest: device.digest.clone(),
            office: None,
        }
    }
}

#[cfg(test)]
mod tests;
