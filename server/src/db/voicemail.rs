//! What people see of messages and mailboxes, and what they may do with them.
//!
//! What someone asks for shows at once: it is written down as `wanted`, and stays until the files
//! of the engine agree.

use std::time::SystemTime;

use sqlx::{Row, SqliteConnection, SqliteExecutor, sqlite::SqliteRow};

use super::{
    Action, Caller, Db, DbError, add_mailbox, from_unix_seconds, mail::add_notice, mailbox_from,
    text, unix_seconds,
};
use crate::types::{
    CallerNumber, DeviceId, DisplayName, ExtensionNumber, MailAddress, MailboxId, MessageId,
    SecretHash,
};

#[derive(Debug, Clone)]
pub struct VoicemailSettings {
    pub on: bool,
    pub desk_listening: bool,
    pub mail_to: Option<MailAddress>,
    pub mail_confirmed: bool,
    pub mail_recording: bool,
    pub mail_link: bool,
}

/// What is `None` stays as it is.
#[derive(Debug, Clone, Default)]
pub struct VoicemailChange {
    pub on: Option<bool>,
    pub desk_listening: Option<bool>,
    /// `Some(None)` takes the address away.
    pub mail_to: Option<Option<MailAddress>>,
    pub mail_recording: Option<bool>,
    pub mail_link: Option<bool>,
}

/// A message as it is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub id: MessageId,
    pub left_at: SystemTime,
    pub seconds: u32,
    pub from_number: Option<CallerNumber>,
    /// Only for our own phones. Nobody checks a name that a caller sends.
    pub from_name: Option<DisplayName>,
    pub heard: bool,
}

/// Where a message is, and whose it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessagePlace {
    pub number: ExtensionNumber,
    pub mailbox: MailboxId,
    pub message: MessageId,
}

/// Whose messages someone may have.
#[derive(Debug, Clone, Copy)]
pub enum Owner<'a> {
    /// The administrator, for every extension.
    Everyone,
    /// The extension of this device.
    Device(&'a DeviceId),
    /// Only the one message that this key was made for.
    Link(&'a SecretHash),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wanted {
    Heard,
    Delete,
}

impl Wanted {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Heard => "heard",
            Self::Delete => "delete",
        }
    }
}

/// A message that a link leads to.
#[derive(Debug, Clone)]
pub struct LinkedMessage {
    pub number: ExtensionNumber,
    pub name: DisplayName,
    pub message: Message,
    pub expires_at: SystemTime,
    pub place: MessagePlace,
    /// Where a new link would go. `None` if mail to it is not possible any more.
    pub mail: Option<(MailAddress, MailOptions)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MailOptions {
    pub recording: bool,
    pub link: bool,
}

/// Where a test mail goes.
#[derive(Debug, Clone)]
pub struct ConfirmTarget {
    pub name: DisplayName,
    pub mailbox: MailboxId,
    pub to: Option<MailAddress>,
    pub confirmed: bool,
}

/// The key of a link, as far as the database knows it.
#[derive(Debug, Clone)]
pub struct NewLink {
    pub key: SecretHash,
    pub expires_at: SystemTime,
}

/// The columns that `message_from` reads.
pub(super) const MESSAGE: &str =
    "v.id, v.left_at, v.seconds, v.from_number, v.from_name, v.heard, v.wanted";

/// The columns that `place_from` reads.
pub(super) const PLACE: &str = "v.id, e.number, e.mailbox";

pub(super) const JOINED: &str = "voicemail v JOIN extensions e ON e.id = v.extension_id";

/// Whose messages there are. `?1` is the kind of owner, `?2` who that is, and `?3` the time.
const OWNED: &str = "v.wanted IS NOT 'delete' AND CASE ?1 \
    WHEN 'everyone' THEN 1 \
    WHEN 'device' THEN v.extension_id = (SELECT extension_id FROM devices WHERE username = ?2) \
    WHEN 'link' THEN v.link_hash = ?2 AND v.link_expires_at > ?3 \
    ELSE 0 END";

impl Owner<'_> {
    fn kind_and_name(self) -> (&'static str, String) {
        match self {
            Self::Everyone => ("everyone", String::new()),
            Self::Device(username) => ("device", username.to_string()),
            Self::Link(key) => ("link", key.to_hex()),
        }
    }
}

impl Db {
    pub async fn voicemail(
        &self,
        number: &ExtensionNumber,
    ) -> Result<(VoicemailSettings, Vec<Message>), DbError> {
        let mut tx = self.pool.begin().await?;
        let row = sqlx::query(
            "SELECT voicemail, desk_listening, mail_to, mail_confirmed, mail_recording, mail_link \
             FROM extensions WHERE number = ?",
        )
        .bind(number.as_str())
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(DbError::NotFound)?;
        let settings = VoicemailSettings {
            on: row.try_get("voicemail")?,
            desk_listening: row.try_get("desk_listening")?,
            mail_to: address_from(&row)?,
            mail_confirmed: row.try_get("mail_confirmed")?,
            mail_recording: row.try_get("mail_recording")?,
            mail_link: row.try_get("mail_link")?,
        };
        let sql = format!(
            "SELECT {MESSAGE} FROM {JOINED} WHERE e.number = ? AND v.wanted IS NOT 'delete' \
             ORDER BY v.left_at DESC, v.id"
        );
        let rows = sqlx::query(&sql)
            .bind(number.as_str())
            .fetch_all(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok((settings, messages_from(&rows)?))
    }

    /// The messages of the extension that this device belongs to, newest first.
    pub async fn voicemail_of_device(&self, device: &DeviceId) -> Result<Vec<Message>, DbError> {
        let sql =
            format!("SELECT {MESSAGE} FROM {JOINED} WHERE {OWNED} ORDER BY v.left_at DESC, v.id");
        let (kind, name) = Owner::Device(device).kind_and_name();
        let rows = sqlx::query(&sql)
            .bind(kind)
            .bind(name)
            .bind(unix_seconds(SystemTime::now()))
            .fetch_all(&self.pool)
            .await?;
        messages_from(&rows)
    }

    /// If an address no longer gets mail because of this, whoever has it is told.
    pub async fn change_voicemail(
        &self,
        by: &Caller,
        number: &ExtensionNumber,
        change: &VoicemailChange,
    ) -> Result<(), DbError> {
        let mut site_change = self.begin_site_change(by).await?;
        let tx = &mut site_change.tx;
        let row = sqlx::query(
            "SELECT id, number, name, mail_to, mail_confirmed FROM extensions WHERE number = ?",
        )
        .bind(number.as_str())
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(DbError::NotFound)?;
        let id: &str = row.try_get("id")?;
        sqlx::query(
            "UPDATE extensions SET voicemail = coalesce(?, voicemail), \
             desk_listening = coalesce(?, desk_listening), \
             mail_recording = coalesce(?, mail_recording), \
             mail_link = coalesce(?, mail_link) WHERE id = ?",
        )
        .bind(change.on)
        .bind(change.desk_listening)
        .bind(change.mail_recording)
        .bind(change.mail_link)
        .bind(id)
        .execute(&mut **tx)
        .await?;

        let new_address = change.mail_to.as_ref().map(Option::as_ref);
        let new_address = new_address.map(|address| address.map(MailAddress::expose));
        let new_address = new_address.filter(|new| text(&row, "mail_to").ok() != Some(*new));
        if let Some(address) = new_address {
            sqlx::query(
                "UPDATE extensions SET mail_to = ?, mail_confirmed = 0, \
                 mail_key_hash = NULL, mail_key_expires_at = NULL WHERE id = ?",
            )
            .bind(address)
            .bind(id)
            .execute(&mut **tx)
            .await?;
            add_notice(tx, &row).await?;
        }
        let is_off = change.on == Some(false);
        if new_address.is_some() || is_off || change.mail_link == Some(false) {
            end_links(tx, id).await?;
        }
        if new_address.is_some() || is_off {
            sqlx::query(
                "UPDATE voicemail SET mail = 'none', next_try_at = NULL \
                 WHERE extension_id = ? AND mail = 'waiting'",
            )
            .bind(id)
            .execute(&mut **tx)
            .await?;
        }
        let action = Action::ChangeVoicemail;
        self.record(tx, by, action, number.as_str(), None).await?;
        site_change.commit().await
    }

    /// Gives the number to someone else. Everything that belonged to the person before goes, and
    /// the desk phones stay.
    pub async fn new_person(
        &self,
        by: &Caller,
        number: &ExtensionNumber,
        name: &DisplayName,
    ) -> Result<(), DbError> {
        let mut site_change = self.begin_site_change(by).await?;
        let tx = &mut site_change.tx;
        let row = sqlx::query(
            "SELECT id, number, name, mail_to, mail_confirmed FROM extensions WHERE number = ?",
        )
        .bind(number.as_str())
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(DbError::NotFound)?;
        let id: &str = row.try_get("id")?;
        erase_mailbox_of(tx, number).await?;
        add_notice(tx, &row).await?;
        let mailbox = add_mailbox(tx).await?;
        for sql in [
            "DELETE FROM voicemail WHERE extension_id = ?",
            "DELETE FROM devices WHERE extension_id = ? AND kind = 'mobile'",
            "DELETE FROM pairing_codes WHERE extension_id = ?",
        ] {
            sqlx::query(sql).bind(id).execute(&mut **tx).await?;
        }
        sqlx::query(
            "UPDATE extensions SET name = ?, mailbox = ?, mail_to = NULL, mail_confirmed = 0, \
             mail_key_hash = NULL, mail_key_expires_at = NULL, mail_recording = 0, mail_link = 1 \
             WHERE id = ?",
        )
        .bind(name.as_str())
        .bind(mailbox.0)
        .bind(id)
        .execute(&mut **tx)
        .await?;
        let action = Action::NewPerson;
        self.record(tx, by, action, number.as_str(), None).await?;
        site_change.commit().await
    }

    /// Where to find a message that someone wants to hear, with an entry that they do if `record`
    /// says so.
    pub async fn message_place(
        &self,
        by: &Caller,
        owner: Owner<'_>,
        id: &MessageId,
        record: bool,
    ) -> Result<MessagePlace, DbError> {
        let mut tx = self.begin_for(by).await?;
        let place = place_of(&mut tx, owner, id).await?;
        if record {
            let number = place.number.as_str();
            self.record(&mut tx, by, Action::PlayVoicemail, number, None)
                .await?;
        }
        tx.commit().await?;
        Ok(place)
    }

    /// Marks a message as heard or deletes it. The engine is asked later.
    pub async fn want(
        &self,
        by: &Caller,
        owner: Owner<'_>,
        id: &MessageId,
        wanted: Wanted,
    ) -> Result<(), DbError> {
        let mut tx = self.begin_for(by).await?;
        let place = place_of(&mut tx, owner, id).await?;
        // Someone who presses the button twice has done it once.
        let result = sqlx::query(
            "UPDATE voicemail SET wanted = ?1, \
             mail = CASE mail WHEN 'waiting' THEN 'none' ELSE mail END \
             WHERE id = ?2 AND NOT (?1 = 'heard' AND (heard OR wanted IS NOT NULL))",
        )
        .bind(wanted.as_str())
        .bind(id.to_string())
        .execute(&mut *tx)
        .await?;
        if result.rows_affected() > 0 {
            let action = match wanted {
                Wanted::Heard => Action::MarkVoicemail,
                Wanted::Delete => Action::DeleteVoicemail,
            };
            self.record(&mut tx, by, action, place.number.as_str(), None)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// The message that a key was made for. Asking for a new link works with an expired one.
    pub async fn linked_message(
        &self,
        key: &SecretHash,
        even_expired: bool,
    ) -> Result<LinkedMessage, DbError> {
        let sql = format!(
            "SELECT {MESSAGE}, {PLACE}, v.link_expires_at, e.name AS extension_name, e.mail_to, \
             e.mail_confirmed, e.mail_recording, e.mail_link \
             FROM {JOINED} WHERE v.link_hash = ? AND v.wanted IS NOT 'delete'"
        );
        let row = sqlx::query(&sql)
            .bind(key.to_hex())
            .fetch_optional(&self.pool)
            .await?
            .ok_or(DbError::InvalidLink)?;
        let expires_at = from_unix_seconds(row.try_get("link_expires_at")?);
        if expires_at <= SystemTime::now() && !even_expired {
            return Err(DbError::LinkExpired);
        }
        let options = options_from(&row)?;
        let may_mail = row.try_get("mail_confirmed")? && options.link;
        let place = place_from(&row)?;
        Ok(LinkedMessage {
            number: place.number.clone(),
            name: name_from(&row, "extension_name")?,
            message: message_from(&row)?,
            expires_at,
            place,
            mail: address_from(&row)?
                .filter(|_| may_mail)
                .map(|address| (address, options)),
        })
    }

    /// Puts a new link in the place of another, after it has been mailed. `false` if the link was
    /// ended in the meantime, or the address is no longer the same.
    pub async fn replace_link(
        &self,
        old: &SecretHash,
        to: &MailAddress,
        new: &NewLink,
    ) -> Result<bool, DbError> {
        let result = sqlx::query(
            "UPDATE voicemail SET link_hash = ?, link_expires_at = ? \
             WHERE link_hash = ? AND wanted IS NOT 'delete' AND extension_id IN \
             (SELECT id FROM extensions WHERE mail_to = ? AND mail_confirmed AND mail_link)",
        )
        .bind(new.key.to_hex())
        .bind(unix_seconds(new.expires_at))
        .bind(old.to_hex())
        .bind(to.expose())
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn confirm_target(&self, number: &ExtensionNumber) -> Result<ConfirmTarget, DbError> {
        let row = sqlx::query(
            "SELECT name, mailbox, mail_to, mail_confirmed FROM extensions WHERE number = ?",
        )
        .bind(number.as_str())
        .fetch_optional(&self.pool)
        .await?
        .ok_or(DbError::NotFound)?;
        Ok(ConfirmTarget {
            name: name_from(&row, "name")?,
            mailbox: known_mailbox(&row)?,
            to: address_from(&row)?,
            confirmed: row.try_get("mail_confirmed")?,
        })
    }

    /// Remembers the key that is about to go to this address, so that opening the link confirms
    /// it. `false` if the address has changed or was confirmed in the meantime.
    pub async fn offer_confirmation(
        &self,
        number: &ExtensionNumber,
        to: &MailAddress,
        link: &NewLink,
    ) -> Result<bool, DbError> {
        let result = sqlx::query(
            "UPDATE extensions SET mail_key_hash = ?, mail_key_expires_at = ? \
             WHERE number = ? AND mail_to = ? AND NOT mail_confirmed",
        )
        .bind(link.key.to_hex())
        .bind(unix_seconds(link.expires_at))
        .bind(number.as_str())
        .bind(to.expose())
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn confirm_mail(&self, by: &Caller, key: &SecretHash) -> Result<(), DbError> {
        // Anyone can ask for this, and only one change can go on at a time. So a key has to be good
        // before it holds up anybody.
        extension_with_mail_key(&self.pool, key).await?;
        let mut tx = self.begin_for(by).await?;
        let row = extension_with_mail_key(&mut *tx, key).await?;
        sqlx::query(
            "UPDATE extensions SET mail_confirmed = 1, mail_key_hash = NULL, \
             mail_key_expires_at = NULL WHERE id = ?",
        )
        .bind(row.try_get::<&str, _>("id")?)
        .execute(&mut *tx)
        .await?;
        let number = String::from_utf8_lossy(row.try_get("number")?);
        self.record(&mut tx, by, Action::ConfirmMail, &number, None)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Whether there should be any message on the disk.
    pub async fn has_voicemail(&self) -> Result<bool, DbError> {
        let row = sqlx::query("SELECT 1 FROM voicemail WHERE wanted IS NOT 'delete' LIMIT 1")
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.is_some())
    }
}

async fn extension_with_mail_key(
    executor: impl SqliteExecutor<'_>,
    key: &SecretHash,
) -> Result<SqliteRow, DbError> {
    let row = sqlx::query(
        "SELECT id, number, mail_key_expires_at FROM extensions WHERE mail_key_hash = ?",
    )
    .bind(key.to_hex())
    .fetch_optional(executor)
    .await?
    .ok_or(DbError::InvalidLink)?;
    if row.try_get::<i64, _>("mail_key_expires_at")? <= unix_seconds(SystemTime::now()) {
        return Err(DbError::LinkExpired);
    }
    Ok(row)
}

async fn end_links(connection: &mut SqliteConnection, extension_id: &str) -> Result<(), DbError> {
    sqlx::query(
        "UPDATE voicemail SET link_hash = NULL, link_expires_at = NULL WHERE extension_id = ?",
    )
    .bind(extension_id)
    .execute(connection)
    .await?;
    Ok(())
}

/// Has the files of the extension's mailbox deleted, however long that takes. Give this the
/// transaction that takes the mailbox away from the extension.
pub(super) async fn erase_mailbox_of(
    connection: &mut SqliteConnection,
    number: &ExtensionNumber,
) -> Result<(), DbError> {
    // A mailbox that is not valid is none, and has no files.
    sqlx::query(
        "INSERT INTO mailboxes (id, state) SELECT mailbox, 'erase' FROM extensions \
         WHERE number = ? AND mailbox BETWEEN 1 AND 4294967295 \
         ON CONFLICT (id) DO UPDATE SET state = 'erase'",
    )
    .bind(number.as_str())
    .execute(connection)
    .await?;
    Ok(())
}

/// Finds a message that this owner may have. For all others there is no such message.
async fn place_of(
    connection: &mut SqliteConnection,
    owner: Owner<'_>,
    id: &MessageId,
) -> Result<MessagePlace, DbError> {
    let sql = format!("SELECT {PLACE} FROM {JOINED} WHERE {OWNED} AND v.id = ?4");
    let (kind, name) = owner.kind_and_name();
    let row = sqlx::query(&sql)
        .bind(kind)
        .bind(name)
        .bind(unix_seconds(SystemTime::now()))
        .bind(id.to_string())
        .fetch_optional(connection)
        .await?
        .ok_or(DbError::NotFound)?;
    place_from(&row)
}

fn messages_from(rows: &[SqliteRow]) -> Result<Vec<Message>, DbError> {
    rows.iter().map(message_from).collect()
}

pub(super) fn message_from(row: &SqliteRow) -> Result<Message, DbError> {
    let heard: bool = row.try_get("heard")?;
    Ok(Message {
        id: id_from(row)?,
        left_at: from_unix_seconds(row.try_get("left_at")?),
        seconds: row.try_get("seconds")?,
        from_number: text(row, "from_number")?.and_then(CallerNumber::parse),
        from_name: text(row, "from_name")?.and_then(|name| DisplayName::parse(name).ok()),
        heard: heard || wanted_from(row)? == Some(Wanted::Heard),
    })
}

pub(super) fn place_from(row: &SqliteRow) -> Result<MessagePlace, DbError> {
    let number = text(row, "number")?.unwrap_or_default();
    Ok(MessagePlace {
        number: ExtensionNumber::parse(number).map_err(|_| DbError::Corrupt("extension number"))?,
        mailbox: known_mailbox(row)?,
        message: id_from(row)?,
    })
}

fn known_mailbox(row: &SqliteRow) -> Result<MailboxId, DbError> {
    mailbox_from(row)?.ok_or(DbError::Corrupt("mailbox"))
}

pub(super) fn id_from(row: &SqliteRow) -> Result<MessageId, DbError> {
    let id = MessageId::parse(text(row, "id")?.unwrap_or_default());
    id.map_err(|_| DbError::Corrupt("message ID"))
}

pub(super) fn wanted_from(row: &SqliteRow) -> Result<Option<Wanted>, DbError> {
    Ok(match text(row, "wanted")? {
        Some("heard") => Some(Wanted::Heard),
        Some("delete") => Some(Wanted::Delete),
        _ => None,
    })
}

pub(super) fn name_from(row: &SqliteRow, column: &str) -> Result<DisplayName, DbError> {
    let name = DisplayName::parse(text(row, column)?.unwrap_or_default());
    name.map_err(|_| DbError::Corrupt("extension name"))
}

pub(super) fn options_from(row: &SqliteRow) -> Result<MailOptions, DbError> {
    Ok(MailOptions {
        recording: row.try_get("mail_recording")?,
        link: row.try_get("mail_link")?,
    })
}

/// An address that is not valid any more counts as none, so that it can be replaced.
pub(super) fn address_from(row: &SqliteRow) -> Result<Option<MailAddress>, DbError> {
    Ok(text(row, "mail_to")?.and_then(|address| MailAddress::parse(address).ok()))
}

#[cfg(test)]
pub(super) mod tests;
