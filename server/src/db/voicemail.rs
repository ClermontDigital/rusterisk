//! What is known about messages, mailboxes and the mail about them.
//!
//! Asterisk's files say which messages there are. The rows here follow them, and add what Asterisk
//! does not know. What someone asks for shows at once: it is written down as `wanted`, and stays
//! until the files agree.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, SystemTime},
};

use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};

use super::{Action, Caller, Db, DbError, from_unix_seconds, text, unix_seconds};
use crate::types::{
    AsteriskId, CallerNumber, DeviceUsername, DisplayName, ExtensionNumber, Folder, MailAddress,
    MailboxId, MessageId, SecretHash,
};

/// Someone may be listening for an hour, and would leave files behind after that.
const ERASE_FOR: Duration = Duration::from_secs(70 * 60);
/// What is older than this is no news to anyone.
const TOO_OLD_TO_MAIL: Duration = Duration::from_secs(3 * 24 * 60 * 60);

/// A folder at Asterisk has room for 50. With more heard messages than this, the oldest go.
const HEARD_KEPT: usize = 40;
/// From this many new ones on, those that someone has already received by mail count as heard.
const MANY_NEW: usize = 40;
/// From this many new ones on, the administrator has to know.
pub const NEARLY_FULL: i64 = 45;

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

/// Whoever had this address got the messages of the extension until now, and should know that
/// this has ended.
#[derive(Debug, Clone)]
pub struct AddressGone {
    pub number: ExtensionNumber,
    pub name: DisplayName,
    pub address: MailAddress,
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

/// Where Asterisk has a message, and whose it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessagePlace {
    pub number: ExtensionNumber,
    pub mailbox: MailboxId,
    pub message: AsteriskId,
}

/// Whose messages someone may have.
#[derive(Debug, Clone, Copy)]
pub enum Owner<'a> {
    /// The administrator, for every extension.
    Everyone,
    /// The extension of this device.
    Device(&'a DeviceUsername),
    /// Only the one message that this key was made for.
    Link(&'a SecretHash),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wanted {
    Heard,
    Delete,
}

impl Wanted {
    fn as_str(self) -> &'static str {
        match self {
            Self::Heard => "heard",
            Self::Delete => "delete",
        }
    }
}

/// Something that Asterisk still has to be told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WantedChange {
    pub mailbox: MailboxId,
    pub message: AsteriskId,
    pub wanted: Wanted,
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

/// A mail that has to be sent.
#[derive(Debug, Clone)]
pub struct DueMail {
    pub number: ExtensionNumber,
    pub name: DisplayName,
    pub message: Message,
    pub place: MessagePlace,
    pub to: MailAddress,
    pub options: MailOptions,
    /// How often it has failed.
    pub tries: u32,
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

/// A message as it was found on the disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundMessage {
    pub id: AsteriskId,
    pub folder: Folder,
    pub left_at: SystemTime,
    pub seconds: u32,
    pub number: Option<CallerNumber>,
    pub device: Option<DeviceUsername>,
}

/// Everything that was found on the disk.
#[derive(Debug, Default)]
pub struct Found {
    pub mailboxes: HashMap<MailboxId, Vec<FoundMessage>>,
    /// Those that could not be read, or changed all the time. Nothing is known about them.
    pub unknown: HashSet<MailboxId>,
}

/// The columns that `message_from` reads.
const MESSAGE: &str = "v.id, v.left_at, v.seconds, v.from_number, v.heard, v.wanted, \
    (SELECT f.name FROM devices d JOIN extensions f ON f.id = d.extension_id \
     WHERE d.username = v.from_device) AS from_name";

/// The columns that `place_from` reads.
const PLACE: &str = "e.number, e.mailbox, v.msg_id";

const JOINED: &str = "voicemail v JOIN extensions e ON e.id = v.extension_id";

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
    pub async fn voicemail_of_device(
        &self,
        device: &DeviceUsername,
    ) -> Result<Vec<Message>, DbError> {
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

    /// Says whose address no longer gets mail because of this, if it did before.
    pub async fn change_voicemail(
        &self,
        by: &Caller,
        number: &ExtensionNumber,
        change: &VoicemailChange,
    ) -> Result<Option<AddressGone>, DbError> {
        let mut tx = self.begin_for(by).await?;
        let row = sqlx::query(
            "SELECT id, number, name, mail_to, mail_confirmed FROM extensions WHERE number = ?",
        )
        .bind(number.as_str())
        .fetch_optional(&mut *tx)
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
        .execute(&mut *tx)
        .await?;

        let new_address = change.mail_to.as_ref().map(Option::as_ref);
        let new_address = new_address.map(|address| address.map(MailAddress::expose));
        let new_address = new_address.filter(|new| text(&row, "mail_to").ok() != Some(*new));
        let gone = match new_address {
            None => None,
            Some(address) => {
                sqlx::query(
                    "UPDATE extensions SET mail_to = ?, mail_confirmed = 0, \
                     mail_key_hash = NULL, mail_key_expires_at = NULL WHERE id = ?",
                )
                .bind(address)
                .bind(id)
                .execute(&mut *tx)
                .await?;
                address_gone(&row)?
            }
        };
        let is_off = change.on == Some(false);
        if new_address.is_some() || is_off || change.mail_link == Some(false) {
            end_links(&mut tx, id).await?;
        }
        if new_address.is_some() || is_off {
            sqlx::query(
                "UPDATE voicemail SET mail = 'none', next_try_at = NULL \
                 WHERE extension_id = ? AND mail = 'waiting'",
            )
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
        let action = Action::ChangeVoicemail;
        self.record(&mut tx, by, action, number.as_str(), None)
            .await?;
        tx.commit().await?;
        Ok(gone)
    }

    /// Gives the number to someone else. Everything that belonged to the person before goes, and
    /// the desk phones stay. Says the same as `change_voicemail`.
    pub async fn new_person(
        &self,
        by: &Caller,
        number: &ExtensionNumber,
        name: &DisplayName,
    ) -> Result<Option<AddressGone>, DbError> {
        let mut tx = self.begin_for(by).await?;
        let row = sqlx::query(
            "SELECT id, number, name, mail_to, mail_confirmed FROM extensions WHERE number = ?",
        )
        .bind(number.as_str())
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(DbError::NotFound)?;
        let id: &str = row.try_get("id")?;
        erase_mailbox_of(&mut tx, number).await?;
        for sql in [
            "DELETE FROM voicemail WHERE extension_id = ?",
            "DELETE FROM devices WHERE extension_id = ? AND kind = 'mobile'",
            "DELETE FROM pairing_codes WHERE extension_id = ?",
        ] {
            sqlx::query(sql).bind(id).execute(&mut *tx).await?;
        }
        sqlx::query(
            "UPDATE extensions SET name = ?, mailbox = ?, mail_to = NULL, mail_confirmed = 0, \
             mail_key_hash = NULL, mail_key_expires_at = NULL, mail_recording = 0, mail_link = 1 \
             WHERE id = ?",
        )
        .bind(name.as_str())
        .bind(MailboxId::generate().as_str())
        .bind(id)
        .execute(&mut *tx)
        .await?;
        let action = Action::NewPerson;
        self.record(&mut tx, by, action, number.as_str(), None)
            .await?;
        tx.commit().await?;
        address_gone(&row)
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

    /// Marks a message as heard or deletes it. Asterisk is told later.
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
        .bind(id.as_str())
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
            mailbox: mailbox_from(&row)?,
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
        let mut tx = self.begin_for(by).await?;
        let row = sqlx::query(
            "SELECT id, number, mail_key_expires_at FROM extensions WHERE mail_key_hash = ?",
        )
        .bind(key.to_hex())
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(DbError::InvalidLink)?;
        if row.try_get::<i64, _>("mail_key_expires_at")? <= unix_seconds(SystemTime::now()) {
            return Err(DbError::LinkExpired);
        }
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

    /// Whether any message is known.
    pub async fn has_voicemail(&self) -> Result<bool, DbError> {
        let row = sqlx::query("SELECT 1 FROM voicemail LIMIT 1")
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.is_some())
    }

    /// Brings the rows in line with what was found on the disk, and decides what has to change
    /// there. `explained` are the mailboxes that someone is known to have listened to. Says
    /// whether there are messages that should be mailed.
    pub async fn follow_files(
        &self,
        disk: &Found,
        explained: &HashSet<MailboxId>,
        keep_for: Duration,
        now: SystemTime,
    ) -> Result<bool, DbError> {
        let mut tx = self.begin().await?;
        let extensions = sqlx::query(
            "SELECT id, number, mailbox, \
             (voicemail AND mail_confirmed AND mail_to IS NOT NULL) AS mails FROM extensions",
        )
        .fetch_all(&mut *tx)
        .await?;
        let rows = sqlx::query(
            "SELECT id, extension_id, msg_id, left_at, heard, wanted, \
             (mail = 'sent' AND mailed_recording) AS received FROM voicemail ORDER BY left_at, id",
        )
        .fetch_all(&mut *tx)
        .await?;
        let mut known: HashMap<&[u8], Vec<Known>> = HashMap::new();
        for row in &rows {
            let of = known.entry(row.try_get("extension_id")?).or_default();
            of.push(Known::read(row)?);
        }
        let mut is_mail_due = false;
        for row in &extensions {
            let id: &[u8] = row.try_get("id")?;
            let known = known.remove(id).unwrap_or_default();
            let Some(mailbox) = text(row, "mailbox")?.and_then(MailboxId::parse) else {
                continue;
            };
            if disk.unknown.contains(&mailbox) {
                continue;
            }
            let extension = Followed {
                id: String::from_utf8_lossy(id).into_owned(),
                number: String::from_utf8_lossy(row.try_get("number")?).into_owned(),
                mails: row.try_get("mails")?,
                explained: explained.contains(&mailbox),
            };
            let on_disk = disk.mailboxes.get(&mailbox);
            let on_disk = on_disk.map(Vec::as_slice).unwrap_or_default();
            is_mail_due |= self
                .follow(&mut tx, &extension, known, on_disk, keep_for, now)
                .await?;
        }
        tx.commit().await?;
        Ok(is_mail_due)
    }

    async fn follow(
        &self,
        connection: &mut SqliteConnection,
        extension: &Followed,
        known: Vec<Known>,
        on_disk: &[FoundMessage],
        keep_for: Duration,
        now: SystemTime,
    ) -> Result<bool, DbError> {
        let mut is_mail_due = false;
        let mut changed_by_phone = false;
        let mut known: HashMap<String, Known> = known
            .into_iter()
            .map(|known| (known.message.clone(), known))
            .collect();
        // What is there now, oldest first.
        let mut left: Vec<(&FoundMessage, Known)> = Vec::new();
        for message in on_disk {
            let heard = message.folder.is_heard();
            let Some(mut row) = known.remove(message.id.as_str()) else {
                let is_news = !heard && message.left_at + TOO_OLD_TO_MAIL > now;
                let mails = extension.mails && is_news;
                is_mail_due |= mails;
                let id = insert(connection, &extension.id, message, mails).await?;
                left.push((message, Known::new(id, message)));
                continue;
            };
            if row.heard != heard || (heard && row.wanted == Some(Wanted::Heard)) {
                // With a wish of any kind, it may be Asterisk that has done what was asked first.
                // Whoever marks a message and then deletes it is quicker than this.
                changed_by_phone |= row.heard != heard && row.wanted.is_none();
                sqlx::query(
                    "UPDATE voicemail SET heard = ?1, \
                     wanted = CASE WHEN ?1 AND wanted = 'heard' THEN NULL ELSE wanted END, \
                     mail = CASE WHEN ?1 AND mail = 'waiting' THEN 'none' ELSE mail END \
                     WHERE id = ?2",
                )
                .bind(heard)
                .bind(&row.id)
                .execute(&mut *connection)
                .await?;
                row.heard = heard;
                row.wanted = row.wanted.filter(|w| !(heard && *w == Wanted::Heard));
            }
            left.push((message, row));
        }
        for gone in known.into_values() {
            changed_by_phone |= gone.wanted != Some(Wanted::Delete);
            sqlx::query("DELETE FROM voicemail WHERE id = ?")
                .bind(&gone.id)
                .execute(&mut *connection)
                .await?;
        }
        if changed_by_phone && !extension.explained {
            let action = Action::VoicemailChangedByPhone;
            self.record_here(connection, action, &extension.number, None)
                .await?;
        }

        left.sort_by_key(|(message, _)| message.left_at);
        for (wanted, action, rows) in [
            (
                Wanted::Delete,
                Action::DeleteVoicemail,
                to_delete(&left, keep_for, now),
            ),
            (
                Wanted::Heard,
                Action::MarkVoicemail,
                to_mark(&left, keep_for, now),
            ),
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
        Ok(is_mail_due)
    }

    /// What Asterisk still has to be told, oldest message first.
    pub async fn wanted_changes(&self) -> Result<Vec<WantedChange>, DbError> {
        let sql = format!(
            "SELECT {PLACE}, v.wanted FROM {JOINED} WHERE v.wanted IS NOT NULL \
             ORDER BY v.left_at, v.id"
        );
        let rows = sqlx::query(&sql).fetch_all(&self.pool).await?;
        // One bad row must not keep the others from being done.
        Ok(rows
            .iter()
            .filter_map(|row| {
                Some(WantedChange {
                    mailbox: mailbox_from(row).ok()?,
                    message: asterisk_id_from(row).ok()?,
                    wanted: wanted_from(row).ok()??,
                })
            })
            .collect())
    }

    /// Someone listened to a mailbox with `*97`.
    pub async fn record_listening(
        &self,
        mailbox: &MailboxId,
        device: Option<&DeviceUsername>,
    ) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        let row = sqlx::query("SELECT number FROM extensions WHERE mailbox = ?")
            .bind(mailbox.as_str())
            .fetch_optional(&mut *tx)
            .await?;
        // Someone may still listen while the extension is deleted.
        let Some(row) = row else {
            return Ok(());
        };
        let number = String::from_utf8_lossy(row.try_get("number")?);
        self.record_here(&mut tx, Action::ListenVoicemail, &number, device)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Forgets the mailboxes that have been erased for long enough. Says if there were any.
    pub async fn end_erasing(&self, now: SystemTime) -> Result<bool, DbError> {
        let result = sqlx::query("DELETE FROM voicemail_erase WHERE until <= ?")
            .bind(unix_seconds(now))
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    /// The mails that have to be sent now, oldest message first. Those that waited too long are
    /// given up.
    pub async fn due_mails(&self, now: SystemTime) -> Result<Vec<DueMail>, DbError> {
        sqlx::query(
            "UPDATE voicemail SET mail = 'failed', next_try_at = NULL \
             WHERE mail = 'waiting' AND left_at <= ?",
        )
        .bind(unix_seconds(now - TOO_OLD_TO_MAIL))
        .execute(&self.pool)
        .await?;
        let sql = format!(
            "SELECT {MESSAGE}, {PLACE}, v.tries, e.name AS extension_name, e.mail_to, \
             e.mail_recording, e.mail_link \
             FROM {JOINED} WHERE v.mail = 'waiting' AND v.wanted IS NULL \
             AND coalesce(v.next_try_at, 0) <= ? AND e.voicemail AND e.mail_confirmed \
             AND e.mail_to IS NOT NULL ORDER BY v.left_at, v.id"
        );
        let rows = sqlx::query(&sql)
            .bind(unix_seconds(now))
            .fetch_all(&self.pool)
            .await?;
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
            })
        };
        Ok(rows.iter().filter_map(|row| due(row).ok()).collect())
    }

    /// Remembers the key of the link that is about to be mailed. `false` if this mail must not go
    /// out any more.
    pub async fn start_link(
        &self,
        id: &MessageId,
        to: &MailAddress,
        link: &NewLink,
    ) -> Result<bool, DbError> {
        let result = sqlx::query(
            "UPDATE voicemail SET link_hash = ?, link_expires_at = ? \
             WHERE id = ? AND mail = 'waiting' AND wanted IS NULL AND extension_id IN \
             (SELECT id FROM extensions WHERE mail_to = ? AND mail_confirmed AND voicemail \
              AND mail_link)",
        )
        .bind(link.key.to_hex())
        .bind(unix_seconds(link.expires_at))
        .bind(id.as_str())
        .bind(to.expose())
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn mail_sent(&self, ids: &[MessageId], recording: bool) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        for id in ids {
            sqlx::query(
                "UPDATE voicemail SET mail = 'sent', mailed_recording = ?, next_try_at = NULL \
                 WHERE id = ?",
            )
            .bind(recording)
            .bind(id.as_str())
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Without a time for the next try, there is none.
    pub async fn mail_failed(
        &self,
        mails: &[(MessageId, Option<SystemTime>)],
    ) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        for (id, next_try) in mails {
            sqlx::query(
                "UPDATE voicemail SET tries = tries + 1, next_try_at = ?1, \
                 mail = CASE WHEN ?1 IS NULL THEN 'failed' ELSE mail END \
                 WHERE id = ?2 AND mail = 'waiting'",
            )
            .bind(next_try.map(unix_seconds))
            .bind(id.as_str())
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

/// An extension whose messages are being compared.
struct Followed {
    /// As they are stored. They are only used to find rows, and for the record.
    id: String,
    number: String,
    /// Whether new messages are mailed.
    mails: bool,
    explained: bool,
}

/// What the database knows about a message.
struct Known {
    id: String,
    message: String,
    heard: bool,
    wanted: Option<Wanted>,
    /// Someone has the recording in their mail.
    received: bool,
}

impl Known {
    fn read(row: &SqliteRow) -> Result<Self, DbError> {
        Ok(Self {
            id: text(row, "id")?.unwrap_or_default().to_owned(),
            message: text(row, "msg_id")?.unwrap_or_default().to_owned(),
            heard: row.try_get("heard")?,
            wanted: wanted_from(row)?,
            received: row.try_get("received")?,
        })
    }

    fn new(id: MessageId, message: &FoundMessage) -> Self {
        Self {
            id: id.to_string(),
            message: message.id.to_string(),
            heard: message.folder.is_heard(),
            wanted: None,
            received: false,
        }
    }
}

fn is_too_old(message: &FoundMessage, keep_for: Duration, now: SystemTime) -> bool {
    message.left_at + keep_for <= now
}

/// Messages that were kept for long enough, and the oldest heard ones when Asterisk would soon
/// have no room for another.
fn to_delete(
    messages: &[(&FoundMessage, Known)],
    keep_for: Duration,
    now: SystemTime,
) -> Vec<String> {
    let stays = |(_, row): &&(&FoundMessage, Known)| row.wanted != Some(Wanted::Delete);
    let old: Vec<&str> = messages
        .iter()
        .filter(stays)
        .filter(|(message, _)| message.folder == Folder::Old)
        .map(|(_, row)| row.id.as_str())
        .collect();
    let surplus = old.len().saturating_sub(HEARD_KEPT);
    let surplus: HashSet<&str> = old.into_iter().take(surplus).collect();
    messages
        .iter()
        .filter(stays)
        .filter(|(message, row)| {
            is_too_old(message, keep_for, now) || surplus.contains(row.id.as_str())
        })
        .map(|(_, row)| row.id.clone())
        .collect()
}

/// The oldest new messages that someone has already received by mail, when there are many. A
/// message that nobody received stays new, whatever happens.
fn to_mark(
    messages: &[(&FoundMessage, Known)],
    keep_for: Duration,
    now: SystemTime,
) -> Vec<String> {
    let new: Vec<_> = messages
        .iter()
        .filter(|(message, row)| {
            !row.heard && row.wanted.is_none() && !is_too_old(message, keep_for, now)
        })
        .collect();
    let surplus = (new.len() + 1).saturating_sub(MANY_NEW);
    new.iter()
        .filter(|(_, row)| row.received)
        .take(surplus)
        .map(|(_, row)| row.id.clone())
        .collect()
}

async fn insert(
    connection: &mut SqliteConnection,
    extension_id: &str,
    message: &FoundMessage,
    mails: bool,
) -> Result<MessageId, DbError> {
    let id = MessageId::generate();
    sqlx::query(
        "INSERT INTO voicemail \
         (id, extension_id, msg_id, left_at, seconds, from_number, from_device, heard, mail) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id.as_str())
    .bind(extension_id)
    .bind(message.id.as_str())
    .bind(unix_seconds(message.left_at))
    .bind(message.seconds)
    .bind(message.number.as_ref().map(CallerNumber::as_str))
    .bind(message.device.as_ref().map(DeviceUsername::as_str))
    .bind(message.folder.is_heard())
    .bind(if mails { "waiting" } else { "none" })
    .execute(connection)
    .await?;
    Ok(id)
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

/// Has the files of the extension's mailbox deleted. Give this the transaction that takes the
/// mailbox away from the extension.
pub(super) async fn erase_mailbox_of(
    connection: &mut SqliteConnection,
    number: &ExtensionNumber,
) -> Result<(), DbError> {
    sqlx::query(
        "INSERT INTO voicemail_erase (mailbox, until) \
         SELECT mailbox, ? FROM extensions WHERE number = ? AND mailbox IS NOT NULL \
         ON CONFLICT (mailbox) DO UPDATE SET until = excluded.until",
    )
    .bind(unix_seconds(SystemTime::now() + ERASE_FOR))
    .bind(number.as_str())
    .execute(connection)
    .await?;
    Ok(())
}

pub(super) async fn to_erase(connection: &mut SqliteConnection) -> Result<Vec<MailboxId>, DbError> {
    let rows = sqlx::query("SELECT mailbox FROM voicemail_erase WHERE until > ? ORDER BY mailbox")
        .bind(unix_seconds(SystemTime::now()))
        .fetch_all(connection)
        .await?;
    Ok(rows
        .iter()
        .filter_map(|row| mailbox_from(row).ok())
        .collect())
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
        .bind(id.as_str())
        .fetch_optional(connection)
        .await?
        .ok_or(DbError::NotFound)?;
    place_from(&row)
}

fn messages_from(rows: &[SqliteRow]) -> Result<Vec<Message>, DbError> {
    rows.iter().map(message_from).collect()
}

fn message_from(row: &SqliteRow) -> Result<Message, DbError> {
    let id = text(row, "id")?.and_then(MessageId::parse);
    let heard: bool = row.try_get("heard")?;
    Ok(Message {
        id: id.ok_or(DbError::Corrupt("message ID"))?,
        left_at: from_unix_seconds(row.try_get("left_at")?),
        seconds: row.try_get("seconds")?,
        from_number: text(row, "from_number")?.and_then(CallerNumber::parse),
        from_name: text(row, "from_name")?.and_then(|name| DisplayName::parse(name).ok()),
        heard: heard || wanted_from(row)? == Some(Wanted::Heard),
    })
}

fn place_from(row: &SqliteRow) -> Result<MessagePlace, DbError> {
    let number = text(row, "number")?.unwrap_or_default();
    Ok(MessagePlace {
        number: ExtensionNumber::parse(number).map_err(|_| DbError::Corrupt("extension number"))?,
        mailbox: mailbox_from(row)?,
        message: asterisk_id_from(row)?,
    })
}

fn mailbox_from(row: &SqliteRow) -> Result<MailboxId, DbError> {
    let mailbox = text(row, "mailbox")?.and_then(MailboxId::parse);
    mailbox.ok_or(DbError::Corrupt("mailbox"))
}

fn asterisk_id_from(row: &SqliteRow) -> Result<AsteriskId, DbError> {
    let id = text(row, "msg_id")?.and_then(AsteriskId::parse);
    id.ok_or(DbError::Corrupt("message ID of Asterisk"))
}

fn wanted_from(row: &SqliteRow) -> Result<Option<Wanted>, DbError> {
    Ok(match text(row, "wanted")? {
        Some("heard") => Some(Wanted::Heard),
        Some("delete") => Some(Wanted::Delete),
        _ => None,
    })
}

fn name_from(row: &SqliteRow, column: &str) -> Result<DisplayName, DbError> {
    let name = DisplayName::parse(text(row, column)?.unwrap_or_default());
    name.map_err(|_| DbError::Corrupt("extension name"))
}

fn options_from(row: &SqliteRow) -> Result<MailOptions, DbError> {
    Ok(MailOptions {
        recording: row.try_get("mail_recording")?,
        link: row.try_get("mail_link")?,
    })
}

/// An address that is not valid any more counts as none, so that it can be replaced.
fn address_from(row: &SqliteRow) -> Result<Option<MailAddress>, DbError> {
    Ok(text(row, "mail_to")?.and_then(|address| MailAddress::parse(address).ok()))
}

fn address_gone(row: &SqliteRow) -> Result<Option<AddressGone>, DbError> {
    let confirmed: bool = row.try_get("mail_confirmed")?;
    let Some(address) = address_from(row)?.filter(|_| confirmed) else {
        return Ok(None);
    };
    let number = text(row, "number")?.unwrap_or_default();
    Ok(Some(AddressGone {
        number: ExtensionNumber::parse(number).map_err(|_| DbError::Corrupt("extension number"))?,
        name: name_from(row, "name")?,
        address,
    }))
}

#[cfg(test)]
mod tests {
    use super::{
        super::tests::{add, new_code, open, pair},
        *,
    };

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);
    const KEEP: Duration = Duration::from_secs(90 * 24 * 60 * 60);

    fn number(text: &str) -> ExtensionNumber {
        ExtensionNumber::parse(text).unwrap()
    }

    fn address(text: &str) -> MailAddress {
        MailAddress::parse(text).unwrap()
    }

    fn ago(time: Duration) -> SystemTime {
        // As it is stored, without parts of a second.
        from_unix_seconds(unix_seconds(SystemTime::now() - time))
    }

    /// Message number `n`, which was left `n` seconds after `since`.
    fn message(n: u32, folder: Folder, since: SystemTime) -> FoundMessage {
        FoundMessage {
            id: AsteriskId::parse(&format!("1766570000-{n:08x}")).unwrap(),
            folder,
            left_at: since + Duration::from_secs(n.into()),
            seconds: 42,
            number: CallerNumber::parse("+61412345678"),
            device: None,
        }
    }

    async fn mailbox(db: &Db, extension: &str) -> MailboxId {
        let stored = db.extensions().await.unwrap().extensions;
        let found = stored.into_iter().find(|e| e.number.as_str() == extension);
        found.unwrap().mailbox.unwrap().id
    }

    async fn look(db: &Db, mailbox: &MailboxId, messages: Vec<FoundMessage>) -> bool {
        let disk = Found {
            mailboxes: HashMap::from([(mailbox.clone(), messages)]),
            unknown: HashSet::new(),
        };
        let now = SystemTime::now();
        db.follow_files(&disk, &HashSet::new(), KEEP, now)
            .await
            .unwrap()
    }

    async fn messages(db: &Db, extension: &str) -> Vec<Message> {
        db.voicemail(&number(extension)).await.unwrap().1
    }

    async fn confirm(db: &Db, extension: &str, to: &str) {
        let by = Caller::admin();
        let change = VoicemailChange {
            mail_to: Some(Some(address(to))),
            ..VoicemailChange::default()
        };
        db.change_voicemail(&by, &number(extension), &change)
            .await
            .unwrap();
        let key = new_link(to);
        assert!(
            db.offer_confirmation(&number(extension), &address(to), &key)
                .await
                .unwrap()
        );
        db.confirm_mail(&by, &key.key).await.unwrap();
    }

    fn new_link(key: &str) -> NewLink {
        NewLink {
            key: SecretHash::of(key),
            expires_at: SystemTime::now() + 7 * DAY,
        }
    }

    /// The newest actions in the record, newest first, with who did them.
    async fn record(db: &Db, count: usize) -> Vec<(String, String)> {
        let (entries, _) = db.audit(None, 100).await.unwrap();
        let entries = entries.into_iter().take(count);
        entries.map(|e| (e.action, e.who_kind)).collect()
    }

    fn entry(action: &str, who: &str) -> (String, String) {
        (action.into(), who.into())
    }

    #[tokio::test]
    async fn new_extensions_take_messages() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        let (settings, messages) = db.voicemail(&number("101")).await.unwrap();
        assert!(settings.on && settings.desk_listening && settings.mail_link);
        assert!(!settings.mail_confirmed && !settings.mail_recording);
        assert!(settings.mail_to.is_none() && messages.is_empty());
        let unknown = db.voicemail(&number("102")).await;
        assert!(matches!(unknown, Err(DbError::NotFound)));
    }

    #[tokio::test]
    async fn rows_follow_the_files() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        let box_101 = mailbox(&db, "101").await;
        let since = ago(DAY);
        let first = message(1, Folder::Inbox, since);
        let second = message(2, Folder::Old, since);
        assert!(!look(&db, &box_101, vec![second.clone(), first.clone()]).await);
        let shown = messages(&db, "101").await;
        assert_eq!(shown.len(), 2);
        assert_eq!((shown[0].left_at, shown[0].heard), (second.left_at, true));
        assert_eq!((shown[1].left_at, shown[1].heard), (first.left_at, false));
        assert_eq!(shown[1].seconds, 42);
        assert_eq!(shown[1].from_number, first.number);

        // The same again changes nothing, and is not worth an entry.
        let before = record(&db, 100).await;
        look(&db, &box_101, vec![first.clone(), second.clone()]).await;
        assert_eq!(messages(&db, "101").await, shown);
        assert_eq!(record(&db, 100).await, before);

        // Someone listened to the first and deleted the second.
        let first = message(1, Folder::Old, since);
        look(&db, &box_101, vec![first]).await;
        let now = messages(&db, "101").await;
        assert_eq!(now.len(), 1);
        assert_eq!((&now[0].id, now[0].heard), (&shown[1].id, true));
        let by_phone = entry("voicemail_changed_by_phone", "system");
        assert_eq!(record(&db, 1).await, [by_phone]);
    }

    #[tokio::test]
    async fn a_mailbox_that_cannot_be_read_keeps_its_messages() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        let box_101 = mailbox(&db, "101").await;
        look(&db, &box_101, vec![message(1, Folder::Inbox, ago(DAY))]).await;
        let disk = Found {
            mailboxes: HashMap::new(),
            unknown: HashSet::from([box_101]),
        };
        let nobody = HashSet::new();
        db.follow_files(&disk, &nobody, KEEP, SystemTime::now())
            .await
            .unwrap();
        assert_eq!(messages(&db, "101").await.len(), 1);
    }

    #[tokio::test]
    async fn listening_that_is_known_is_recorded_once() {
        let (_dir, db) = open().await;
        let phone = add(&db, "101").await.unwrap();
        let box_101 = mailbox(&db, "101").await;
        look(&db, &box_101, vec![message(1, Folder::Inbox, ago(DAY))]).await;
        db.record_listening(&box_101, Some(&phone)).await.unwrap();
        let explained = HashSet::from([box_101]);
        db.follow_files(&Found::default(), &explained, KEEP, SystemTime::now())
            .await
            .unwrap();
        assert!(messages(&db, "101").await.is_empty());
        let (entries, _) = db.audit(None, 1).await.unwrap();
        assert_eq!(entries[0].action, "listen_voicemail");
        assert_eq!(entries[0].who_name.as_deref(), Some(phone.as_str()));
        assert_eq!(entries[0].extension.as_deref(), Some("101"));
    }

    #[tokio::test]
    async fn what_someone_wants_shows_at_once_and_stays_until_it_is_done() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        let box_101 = mailbox(&db, "101").await;
        let since = ago(DAY);
        let both = vec![
            message(1, Folder::Inbox, since),
            message(2, Folder::Inbox, since),
        ];
        look(&db, &box_101, both.clone()).await;
        let [second, first]: [Message; 2] = messages(&db, "101").await.try_into().unwrap();
        let by = Caller::admin();
        for _ in 0..2 {
            db.want(&by, Owner::Everyone, &first.id, Wanted::Heard)
                .await
                .unwrap();
        }
        db.want(&by, Owner::Everyone, &second.id, Wanted::Delete)
            .await
            .unwrap();
        let again = db.want(&by, Owner::Everyone, &second.id, Wanted::Heard);
        assert!(matches!(again.await, Err(DbError::NotFound)));
        assert_eq!(
            record(&db, 3).await,
            [
                entry("delete_voicemail", "admin-token"),
                entry("mark_voicemail", "admin-token"),
                entry("create_extension", "admin-token"),
            ]
        );
        let shown = messages(&db, "101").await;
        assert_eq!(shown.len(), 1);
        assert!(shown[0].heard);

        // Nothing has happened at Asterisk yet.
        look(&db, &box_101, both).await;
        assert_eq!(messages(&db, "101").await, shown);
        let wanted = db.wanted_changes().await.unwrap();
        let wanted: Vec<_> = wanted
            .iter()
            .map(|change| (change.message.as_str(), change.wanted))
            .collect();
        assert_eq!(
            wanted,
            [
                ("1766570000-00000001", Wanted::Heard),
                ("1766570000-00000002", Wanted::Delete),
            ]
        );

        look(&db, &box_101, vec![message(1, Folder::Old, since)]).await;
        assert!(db.wanted_changes().await.unwrap().is_empty());
        assert_eq!(messages(&db, "101").await, shown);
        // Our own changes were recorded when someone asked for them.
        let newest = entry("delete_voicemail", "admin-token");
        assert_eq!(record(&db, 1).await, [newest]);
    }

    /// Asterisk has moved the message, and before anyone looks, it is to be deleted as well.
    #[tokio::test]
    async fn a_message_that_is_marked_and_then_deleted_was_not_changed_by_a_phone() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        let box_101 = mailbox(&db, "101").await;
        let since = ago(DAY);
        look(&db, &box_101, vec![message(1, Folder::Inbox, since)]).await;
        let id = messages(&db, "101").await.remove(0).id;
        let by = Caller::admin();
        for wanted in [Wanted::Heard, Wanted::Delete] {
            let wants = db.want(&by, Owner::Everyone, &id, wanted);
            wants.await.unwrap();
        }
        look(&db, &box_101, vec![message(1, Folder::Old, since)]).await;
        let wanted = db.wanted_changes().await.unwrap();
        assert_eq!(wanted.len(), 1);
        assert_eq!(wanted[0].wanted, Wanted::Delete);
        look(&db, &box_101, vec![]).await;
        assert_eq!(
            record(&db, 3).await,
            [
                entry("delete_voicemail", "admin-token"),
                entry("mark_voicemail", "admin-token"),
                entry("create_extension", "admin-token"),
            ]
        );
    }

    #[tokio::test]
    async fn everyone_has_only_their_own_messages() {
        let (_dir, db) = open().await;
        let desk = add(&db, "101").await.unwrap();
        let other = add(&db, "102").await.unwrap();
        confirm(&db, "101", "sam@office.example").await;
        let box_101 = mailbox(&db, "101").await;
        let since = ago(DAY);
        let both = vec![
            message(1, Folder::Inbox, since),
            message(2, Folder::Inbox, since),
        ];
        assert!(look(&db, &box_101, both).await);
        let [second, first]: [Message; 2] = messages(&db, "101").await.try_into().unwrap();
        let to = address("sam@office.example");
        let link = new_link("key");
        assert!(db.start_link(&first.id, &to, &link).await.unwrap());

        let by = Caller::admin();
        let wrong = SecretHash::of("wrong");
        for (owner, id, allowed) in [
            (Owner::Everyone, &first.id, true),
            (Owner::Device(&desk), &first.id, true),
            (Owner::Device(&other), &first.id, false),
            (Owner::Link(&link.key), &first.id, true),
            (Owner::Link(&link.key), &second.id, false),
            (Owner::Link(&wrong), &first.id, false),
        ] {
            let place = db.message_place(&by, owner, id, true).await;
            assert_eq!(place.is_ok(), allowed, "{owner:?}");
            if !allowed {
                assert!(matches!(place, Err(DbError::NotFound)));
                let changed = db.want(&by, owner, id, Wanted::Delete).await;
                assert!(matches!(changed, Err(DbError::NotFound)));
            }
        }
        assert_eq!(db.voicemail_of_device(&desk).await.unwrap().len(), 2);
        assert!(db.voicemail_of_device(&other).await.unwrap().is_empty());
        let linked = db.linked_message(&link.key, false).await.unwrap();
        assert_eq!(linked.message.id, first.id);
        let unknown = db.linked_message(&wrong, true).await;
        assert!(matches!(unknown, Err(DbError::InvalidLink)));

        // The link ends with the message, also while Asterisk still has that.
        let deleted = db.want(&by, Owner::Everyone, &first.id, Wanted::Delete);
        deleted.await.unwrap();
        let ended = db.linked_message(&link.key, true).await;
        assert!(matches!(ended, Err(DbError::InvalidLink)));
        let place = db.message_place(&by, Owner::Link(&link.key), &first.id, true);
        assert!(matches!(place.await, Err(DbError::NotFound)));
    }

    #[tokio::test]
    async fn a_link_expires_and_can_be_replaced() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        confirm(&db, "101", "sam@office.example").await;
        let box_101 = mailbox(&db, "101").await;
        look(&db, &box_101, vec![message(1, Folder::Inbox, ago(DAY))]).await;
        let id = messages(&db, "101").await.remove(0).id;
        let to = address("sam@office.example");
        let old = NewLink {
            expires_at: ago(Duration::from_secs(1)),
            ..new_link("old")
        };
        assert!(db.start_link(&id, &to, &old).await.unwrap());
        let by = Caller::admin();
        let expired = db.linked_message(&old.key, false).await;
        assert!(matches!(expired, Err(DbError::LinkExpired)));
        let place = db.message_place(&by, Owner::Link(&old.key), &id, false);
        assert!(matches!(place.await, Err(DbError::NotFound)));

        let linked = db.linked_message(&old.key, true).await.unwrap();
        assert_eq!(linked.mail.unwrap().0.expose(), to.expose());
        let new = new_link("new");
        let eve = address("eve@other.example");
        assert!(!db.replace_link(&old.key, &eve, &new).await.unwrap());
        assert!(db.replace_link(&old.key, &to, &new).await.unwrap());
        assert!(db.linked_message(&new.key, false).await.is_ok());
        let ended = db.linked_message(&old.key, true).await;
        assert!(matches!(ended, Err(DbError::InvalidLink)));
    }

    #[tokio::test]
    async fn links_and_waiting_mails_end_with_what_they_were_for() {
        let off = VoicemailChange {
            on: Some(false),
            ..VoicemailChange::default()
        };
        let no_links = VoicemailChange {
            mail_link: Some(false),
            ..VoicemailChange::default()
        };
        let no_address = VoicemailChange {
            mail_to: Some(None),
            ..VoicemailChange::default()
        };
        let same = VoicemailChange {
            mail_to: Some(Some(address("sam@office.example"))),
            ..VoicemailChange::default()
        };
        // The last two say whether the link and the mail are still good.
        for (change, told, link_works, mail_waits) in [
            (off, false, false, false),
            (no_links, false, false, true),
            (no_address, true, false, false),
            (same, false, true, true),
        ] {
            let (_dir, db) = open().await;
            add(&db, "101").await.unwrap();
            confirm(&db, "101", "sam@office.example").await;
            let box_101 = mailbox(&db, "101").await;
            look(&db, &box_101, vec![message(1, Folder::Inbox, ago(DAY))]).await;
            let id = messages(&db, "101").await.remove(0).id;
            let to = address("sam@office.example");
            let link = new_link("key");
            assert!(db.start_link(&id, &to, &link).await.unwrap());

            let by = Caller::admin();
            let gone = db.change_voicemail(&by, &number("101"), &change).await;
            assert_eq!(gone.unwrap().is_some(), told, "{change:?}");
            let linked = db.linked_message(&link.key, false).await;
            assert_eq!(linked.is_ok(), link_works, "{change:?}");
            let due = db.due_mails(SystemTime::now()).await.unwrap();
            assert_eq!(!due.is_empty(), mail_waits, "{change:?}");
            // Whatever happened, the message is still there.
            assert_eq!(messages(&db, "101").await.len(), 1);
        }
    }

    #[tokio::test]
    async fn nothing_is_mailed_before_the_address_is_confirmed() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        let by = Caller::admin();
        let to = address("sam@office.example");
        let change = VoicemailChange {
            mail_to: Some(Some(to.clone())),
            ..VoicemailChange::default()
        };
        let gone = db.change_voicemail(&by, &number("101"), &change).await;
        assert!(gone.unwrap().is_none(), "nobody had the messages before");
        let box_101 = mailbox(&db, "101").await;
        let since = ago(DAY);
        let first = message(1, Folder::Inbox, since);
        assert!(!look(&db, &box_101, vec![first.clone()]).await);

        let expired = NewLink {
            expires_at: ago(Duration::from_secs(1)),
            ..new_link("expired")
        };
        for (link, eve) in [(&expired, false), (&new_link("key"), true)] {
            let number = number("101");
            let other = address("eve@other.example");
            let to = if eve { &other } else { &to };
            assert_eq!(
                db.offer_confirmation(&number, to, link).await.unwrap(),
                !eve
            );
        }
        let result = db.confirm_mail(&by, &expired.key).await;
        assert!(matches!(result, Err(DbError::LinkExpired)));
        let link = new_link("key");
        assert!(
            db.offer_confirmation(&number("101"), &to, &link)
                .await
                .unwrap()
        );
        db.confirm_mail(&by, &link.key).await.unwrap();
        let again = db.confirm_mail(&by, &link.key).await;
        assert!(matches!(again, Err(DbError::InvalidLink)));
        assert_eq!(record(&db, 1).await, [entry("confirm_mail", "admin-token")]);

        // Only what came after that is mailed.
        let second = message(2, Folder::Inbox, since);
        assert!(look(&db, &box_101, vec![first, second.clone()]).await);
        let due = db.due_mails(SystemTime::now()).await.unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].message.left_at, second.left_at);
        assert_eq!(due[0].to.expose(), to.expose());
    }

    #[tokio::test]
    async fn mails_are_sent_once_tried_again_and_given_up() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        confirm(&db, "101", "sam@office.example").await;
        let box_101 = mailbox(&db, "101").await;
        let since = ago(DAY);
        let mut on_disk: Vec<_> = (1..=4).map(|n| message(n, Folder::Inbox, since)).collect();
        // This one is from before the server was away for a long time.
        on_disk.push(message(5, Folder::Inbox, ago(4 * DAY)));
        look(&db, &box_101, on_disk).await;
        let now = SystemTime::now();
        let due = db.due_mails(now).await.unwrap();
        assert_eq!(due.len(), 4);
        let ids: Vec<_> = due.into_iter().map(|mail| mail.message.id).collect();
        db.mail_sent(&ids[..1], true).await.unwrap();
        let later = now + Duration::from_secs(60);
        db.mail_failed(&[(ids[1].clone(), Some(later)), (ids[2].clone(), None)])
            .await
            .unwrap();
        let due = db.due_mails(now).await.unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!((&due[0].message.id, due[0].tries), (&ids[3], 0));
        let due = db.due_mails(later).await.unwrap();
        let due: Vec<_> = due.iter().map(|m| (&m.message.id, m.tries)).collect();
        assert_eq!(due, [(&ids[1], 1), (&ids[3], 0)]);
        assert!(db.due_mails(now + 3 * DAY).await.unwrap().is_empty());
        assert!(db.due_mails(later).await.unwrap().is_empty(), "given up");
    }

    #[tokio::test]
    async fn old_messages_and_too_many_heard_ones_go() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        let box_101 = mailbox(&db, "101").await;
        let since = ago(DAY);
        let mut on_disk: Vec<_> = (1..=42).map(|n| message(n, Folder::Old, since)).collect();
        // Someone put these aside, where they take no room from the others.
        on_disk.extend((43..=60).map(|n| message(n, Folder::Work, since)));
        on_disk.push(message(61, Folder::Inbox, ago(KEEP + DAY)));
        look(&db, &box_101, on_disk).await;
        let wanted = db.wanted_changes().await.unwrap();
        let wanted: Vec<_> = wanted
            .iter()
            .map(|change| (change.message.as_str(), change.wanted))
            .collect();
        assert_eq!(
            wanted,
            [
                ("1766570000-0000003d", Wanted::Delete),
                ("1766570000-00000001", Wanted::Delete),
                ("1766570000-00000002", Wanted::Delete),
            ]
        );
        assert_eq!(record(&db, 1).await, [entry("delete_voicemail", "system")]);
    }

    /// From 40 new messages on, those that were mailed with their recording count as heard, and
    /// never one that nobody has received.
    #[tokio::test]
    async fn room_is_made_only_for_what_someone_has_received() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        confirm(&db, "101", "sam@office.example").await;
        let box_101 = mailbox(&db, "101").await;
        let since = ago(DAY);
        let inbox = |count: u32| -> Vec<_> {
            (1..=count)
                .map(|n| message(n, Folder::Inbox, since))
                .collect()
        };
        look(&db, &box_101, inbox(39)).await;
        let due = db.due_mails(SystemTime::now()).await.unwrap();
        let ids: Vec<_> = due.into_iter().map(|mail| mail.message.id).collect();
        db.mail_sent(&ids[1..2], true).await.unwrap();
        db.mail_sent(&ids[2..3], false).await.unwrap();
        db.mail_sent(&ids[3..6], true).await.unwrap();
        look(&db, &box_101, inbox(39)).await;
        assert!(db.wanted_changes().await.unwrap().is_empty());

        look(&db, &box_101, inbox(41)).await;
        let changes = db.wanted_changes().await.unwrap();
        let changes: Vec<_> = changes
            .iter()
            .map(|change| (change.message.as_str(), change.wanted))
            .collect();
        assert_eq!(
            changes,
            [
                ("1766570000-00000002", Wanted::Heard),
                ("1766570000-00000004", Wanted::Heard),
            ]
        );
        assert_eq!(record(&db, 1).await, [entry("mark_voicemail", "system")]);

        // 41 new ones, of which 4 can go, and 2 already have. The administrator hears of it.
        let nearly_full = async || db.extensions().await.unwrap().extensions[0].nearly_full;
        assert!(!nearly_full().await);
        look(&db, &box_101, inbox(49)).await;
        assert_eq!(db.wanted_changes().await.unwrap().len(), 4);
        assert!(nearly_full().await);
    }

    #[tokio::test]
    async fn a_new_person_gets_nothing_of_the_one_before() {
        let (_dir, db) = open().await;
        let desk = add(&db, "101").await.unwrap();
        let used = new_code(&db, "101", DAY).await;
        let (mobile, token) = pair(&db, &used).await.unwrap();
        let unused = new_code(&db, "101", DAY).await;
        confirm(&db, "101", "sam@office.example").await;
        let old_box = mailbox(&db, "101").await;
        look(&db, &old_box, vec![message(1, Folder::Inbox, ago(DAY))]).await;
        let id = messages(&db, "101").await.remove(0).id;
        let link = new_link("key");
        let to = address("sam@office.example");
        assert!(db.start_link(&id, &to, &link).await.unwrap());

        let by = Caller::admin();
        let name = DisplayName::parse("Alex").unwrap();
        let gone = db.new_person(&by, &number("101"), &name).await.unwrap();
        let gone = gone.unwrap();
        assert_eq!(gone.address.expose(), to.expose());
        assert_eq!(gone.name.as_str(), "Reception", "they know the old name");
        assert_eq!(record(&db, 1).await, [entry("new_person", "admin-token")]);

        let stored = db.extensions().await.unwrap();
        let extension = &stored.extensions[0];
        assert_eq!(extension.name, name);
        let devices: Vec<_> = extension.devices.iter().map(|d| &d.username).collect();
        assert_eq!(devices, [&desk], "without {mobile}");
        let new_box = extension.mailbox.clone().unwrap();
        assert!(new_box.on);
        assert_ne!(new_box.id, old_box);
        assert_eq!(stored.erase, std::slice::from_ref(&old_box));

        assert!(db.device_with_token(&token).await.unwrap().is_none());
        assert!(pair(&db, &unused).await.is_err());
        let linked = db.linked_message(&link.key, true).await;
        assert!(matches!(linked, Err(DbError::InvalidLink)));
        let (settings, messages) = db.voicemail(&number("101")).await.unwrap();
        assert!(settings.mail_to.is_none() && !settings.mail_confirmed);
        assert!(messages.is_empty());
        // The files are still there for a while, and belong to nobody.
        look(&db, &old_box, vec![message(1, Folder::Inbox, ago(DAY))]).await;
        assert!(db.voicemail(&number("101")).await.unwrap().1.is_empty());

        let nobody = db.new_person(&by, &number("102"), &name).await;
        assert!(matches!(nobody, Err(DbError::NotFound)));
    }

    #[tokio::test]
    async fn the_files_of_a_deleted_extension_are_erased_for_a_while() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        confirm(&db, "101", "sam@office.example").await;
        let old_box = mailbox(&db, "101").await;
        look(&db, &old_box, vec![message(1, Folder::Inbox, ago(DAY))]).await;
        let id = messages(&db, "101").await.remove(0).id;
        let (link, to) = (new_link("key"), address("sam@office.example"));
        assert!(db.start_link(&id, &to, &link).await.unwrap());
        let by = Caller::admin();
        db.delete_extension(&by, &number("101")).await.unwrap();
        // Nobody can hear them any more, long before the files go.
        let ended = db.linked_message(&link.key, true).await;
        assert!(matches!(ended, Err(DbError::InvalidLink)));
        let place = db.message_place(&by, Owner::Everyone, &id, true);
        assert!(matches!(place.await, Err(DbError::NotFound)));
        assert_eq!(
            db.extensions().await.unwrap().erase,
            std::slice::from_ref(&old_box)
        );
        let now = SystemTime::now();
        assert!(!db.end_erasing(now + ERASE_FOR / 2).await.unwrap());
        assert!(db.end_erasing(now + ERASE_FOR).await.unwrap());
        assert!(db.extensions().await.unwrap().erase.is_empty());

        // The number comes back with another mailbox.
        add(&db, "101").await.unwrap();
        assert_ne!(mailbox(&db, "101").await, old_box);
    }

    #[tokio::test]
    async fn our_own_phones_are_named_and_nobody_else() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        let caller = add(&db, "102").await.unwrap();
        let by = Caller::admin();
        let name = DisplayName::parse("Alex").unwrap();
        db.rename_extension(&by, &number("102"), &name)
            .await
            .unwrap();
        let box_101 = mailbox(&db, "101").await;
        let since = ago(DAY);
        let from = |n, device| FoundMessage {
            device,
            ..message(n, Folder::Inbox, since)
        };
        let removed = DeviceUsername::generate();
        let on_disk = vec![from(1, Some(caller)), from(2, Some(removed)), from(3, None)];
        look(&db, &box_101, on_disk).await;
        let names: Vec<_> = messages(&db, "101")
            .await
            .into_iter()
            .map(|message| message.from_name)
            .collect();
        assert_eq!(names, [None, None, Some(name)]);
    }

    /// One bad row must not keep anyone from calling, or the other messages from being listed.
    #[tokio::test]
    async fn a_damaged_mailbox_does_not_stop_calls() {
        let (_dir, db) = open().await;
        for extension in ["101", "102"] {
            add(&db, extension).await.unwrap();
        }
        let good = mailbox(&db, "102").await;
        sqlx::query("UPDATE extensions SET mailbox = '../../etc' WHERE number = '101'")
            .execute(&db.pool)
            .await
            .unwrap();
        let stored = db.extensions().await.unwrap();
        assert_eq!(stored.extensions.len(), 2);
        assert_eq!(stored.extensions[0].mailbox, None);
        assert_eq!(stored.problems.len(), 1);
        look(&db, &good, vec![message(1, Folder::Inbox, ago(DAY))]).await;
        assert_eq!(messages(&db, "102").await.len(), 1);
        // Its name does not reach the shell script that erases mailboxes.
        db.delete_extension(&Caller::admin(), &number("101"))
            .await
            .unwrap();
        assert!(db.extensions().await.unwrap().erase.is_empty());
    }
}
