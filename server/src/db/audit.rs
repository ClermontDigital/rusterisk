//! The record of who changed what, and from where.
//!
//! An entry is written together with the change it describes, so there is never one without the
//! other. Nothing in it is secret.

use std::{net::IpAddr, time::SystemTime};

use sqlx::{Row, SqliteConnection};

use super::{Db, DbError, from_unix_seconds, unix_seconds};
use crate::types::{AccountName, DeviceId, SecretHash};

/// Who is asking, and from where.
#[derive(Debug, Clone)]
pub struct Caller {
    pub who: Who,
    pub address: IpAddr,
    /// The session of someone who is signed in. Every change looks it up again.
    pub session: Option<SecretHash>,
}

impl Caller {
    /// Someone who has just proved who they are, and has no session yet.
    pub(super) fn arriving(name: &AccountName, address: IpAddr) -> Self {
        Self {
            who: Who::Account(name.clone()),
            address,
            session: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Who {
    /// Someone who is signed in.
    Account(AccountName),
    /// Whoever has the token that works until there is an account.
    AdminToken,
    Device(DeviceId),
    /// Someone with a pairing code, which may turn out not to be valid.
    PairingCode,
    /// Someone with the key from a link in a mail, which may turn out not to be valid.
    MailLink,
    /// Someone who has not proved anything yet.
    Unknown,
}

impl Who {
    /// The kind keeps names apart: an account can be called "unknown", or like a device.
    fn kind_and_name(&self) -> (&'static str, Option<&str>) {
        match self {
            Self::Account(name) => ("account", Some(name.as_str())),
            Self::AdminToken => ("admin-token", None),
            Self::Device(username) => ("device", Some(username.as_str())),
            Self::PairingCode => ("pairing-code", None),
            Self::MailLink => ("mail-link", None),
            Self::Unknown => ("unknown", None),
        }
    }
}

/// `rusterisk-server` run by hand on the machine.
const COMMAND: (&str, Option<&str>) = ("command", None);
/// Something that nobody asked this service for.
const SYSTEM: (&str, Option<&str>) = ("system", None);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    CreateExtension,
    RenameExtension,
    DeleteExtension,
    AddDeskPhone,
    OfferPairing,
    /// Before a phone used it.
    CancelPairing,
    Pair,
    /// By someone who is signed in, or by the device itself when it signs out.
    DeleteDevice,
    /// Someone was given a setup code.
    OfferAccount,
    CreateAccount,
    /// Everything that lets the account sign in was taken away.
    ResetAccount,
    /// Someone set up an account again after that.
    RestoreAccount,
    DeleteAccount,
    ChangePassword,
    ReplaceAuthenticator,
    /// Instead of the authenticator, which may be in other hands.
    UseRecoveryCode,
    SignIn,
    /// The settings of a mailbox.
    ChangeVoicemail,
    /// Someone opened the link in the test mail.
    ConfirmMail,
    /// The number was given to someone else.
    NewPerson,
    PlayVoicemail,
    MarkVoicemail,
    DeleteVoicemail,
    /// Someone heard or deleted messages with `*97`.
    ListenVoicemail,
    /// The engine was given a site again with which it had failed.
    TrySiteAgain,
}

impl Action {
    fn as_str(self) -> &'static str {
        match self {
            Self::CreateExtension => "create_extension",
            Self::RenameExtension => "rename_extension",
            Self::DeleteExtension => "delete_extension",
            Self::AddDeskPhone => "add_desk_phone",
            Self::OfferPairing => "offer_pairing",
            Self::CancelPairing => "cancel_pairing",
            Self::Pair => "pair",
            Self::DeleteDevice => "delete_device",
            Self::OfferAccount => "offer_account",
            Self::CreateAccount => "create_account",
            Self::ResetAccount => "reset_account",
            Self::RestoreAccount => "restore_account",
            Self::DeleteAccount => "delete_account",
            Self::ChangePassword => "change_password",
            Self::ReplaceAuthenticator => "replace_authenticator",
            Self::UseRecoveryCode => "use_recovery_code",
            Self::SignIn => "sign_in",
            Self::ChangeVoicemail => "change_voicemail",
            Self::ConfirmMail => "confirm_mail",
            Self::NewPerson => "new_person",
            Self::PlayVoicemail => "play_voicemail",
            Self::MarkVoicemail => "mark_voicemail",
            Self::DeleteVoicemail => "delete_voicemail",
            Self::ListenVoicemail => "listen_voicemail",
            Self::TrySiteAgain => "try_site_again",
        }
    }

    /// People sign in and listen to messages every day, and that must not push out what they
    /// changed.
    fn kind(self) -> &'static str {
        match self {
            Self::SignIn => SIGN_IN,
            Self::PlayVoicemail
            | Self::MarkVoicemail
            | Self::DeleteVoicemail
            | Self::ListenVoicemail => VOICEMAIL,
            _ => CHANGE,
        }
    }
}

/// What someone tried without a valid password, token or code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Refusal {
    /// With the admin token.
    AdminSignIn,
    DeviceSignIn,
    Pair,
    /// With a name and password.
    SignIn,
    /// The same, with the right password and a wrong second factor. Someone may know the password.
    SecondFactor,
    /// With a setup code.
    SetUp,
    /// By someone who is signed in.
    Confirm,
    /// With the key from a link in a mail.
    MailLink,
}

impl Refusal {
    fn as_str(self) -> &'static str {
        match self {
            Self::AdminSignIn => "admin_sign_in",
            Self::DeviceSignIn => "device_sign_in",
            Self::Pair => "pair",
            Self::SignIn => "sign_in",
            Self::SecondFactor => "second_factor",
            Self::SetUp => "set_up",
            Self::Confirm => "confirm",
            Self::MailLink => "voicemail_link",
        }
    }
}

/// How many of the newest entries are kept. Each kind is counted apart: anyone can cause refusals,
/// and any phone can call an emergency number, so they must not push out the changes.
#[derive(Debug, Clone, Copy)]
pub(super) struct Keep {
    pub changes: u32,
    pub refusals: u32,
    pub emergencies: u32,
    pub sign_ins: u32,
    pub voicemail: u32,
}

impl Default for Keep {
    fn default() -> Self {
        Self {
            changes: 10_000,
            refusals: 1_000,
            emergencies: 1_000,
            sign_ins: 1_000,
            voicemail: 10_000,
        }
    }
}

const CHANGE: &str = "change";
const REFUSAL: &str = "refusal";
const EMERGENCY: &str = "emergency";
const SIGN_IN: &str = "sign-in";
const VOICEMAIL: &str = "voicemail";

/// Everything but who and what is only there when it applies.
#[derive(Default)]
struct Entry<'a> {
    kind: &'static str,
    action: &'static str,
    who: (&'static str, Option<&'a str>),
    address: Option<IpAddr>,
    extension: Option<&'a str>,
    device: Option<&'a str>,
    account: Option<&'a str>,
    number: Option<&'a str>,
}

/// An entry as it is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEntry {
    pub id: i64,
    pub at: SystemTime,
    pub refused: bool,
    pub action: String,
    pub who_kind: String,
    pub who_name: Option<String>,
    pub address: Option<String>,
    pub extension: Option<String>,
    pub device: Option<String>,
    pub account: Option<String>,
    pub number: Option<String>,
}

impl Db {
    /// Give this the transaction of the change itself. The number is as it is stored, because an
    /// invalid one must not keep a phone from being removed.
    pub(super) async fn record(
        &self,
        connection: &mut SqliteConnection,
        by: &Caller,
        action: Action,
        extension: &str,
        device: Option<&DeviceId>,
    ) -> Result<(), DbError> {
        let entry = Entry {
            kind: action.kind(),
            action: action.as_str(),
            who: by.who.kind_and_name(),
            address: Some(by.address),
            extension: Some(extension),
            device: device.map(DeviceId::as_str),
            ..Entry::default()
        };
        self.write(connection, &entry).await
    }

    /// The same for something about the site as a whole.
    pub(super) async fn record_site(
        &self,
        connection: &mut SqliteConnection,
        by: &Caller,
        action: Action,
    ) -> Result<(), DbError> {
        let entry = Entry {
            kind: action.kind(),
            action: action.as_str(),
            who: by.who.kind_and_name(),
            address: Some(by.address),
            ..Entry::default()
        };
        self.write(connection, &entry).await
    }

    /// The same for a change to an account. Without a caller it was made on the machine itself.
    pub(super) async fn record_account(
        &self,
        connection: &mut SqliteConnection,
        by: Option<&Caller>,
        action: Action,
        account: Option<&AccountName>,
    ) -> Result<(), DbError> {
        let entry = Entry {
            kind: action.kind(),
            action: action.as_str(),
            who: by.map_or(COMMAND, |by| by.who.kind_and_name()),
            address: by.map(|by| by.address),
            account: account.map(AccountName::as_str),
            ..Entry::default()
        };
        self.write(connection, &entry).await
    }

    /// The removal of an account whose name may not be a valid one. Only the command does that.
    pub(super) async fn record_damaged_account(
        &self,
        connection: &mut SqliteConnection,
        shown: &str,
    ) -> Result<(), DbError> {
        let entry = Entry {
            kind: CHANGE,
            action: Action::DeleteAccount.as_str(),
            who: COMMAND,
            account: Some(shown),
            ..Entry::default()
        };
        self.write(connection, &entry).await
    }

    /// Name the account only if it exists: people type passwords into the wrong field.
    pub async fn record_refusal(
        &self,
        refusal: Refusal,
        address: IpAddr,
        account: Option<&AccountName>,
    ) -> Result<(), DbError> {
        let entry = Entry {
            kind: REFUSAL,
            action: refusal.as_str(),
            who: Who::Unknown.kind_and_name(),
            address: Some(address),
            account: account.map(AccountName::as_str),
            ..Entry::default()
        };
        let mut tx = self.begin().await?;
        self.write(&mut tx, &entry).await?;
        tx.commit().await?;
        Ok(())
    }

    /// A phone called an emergency number. The engine says so after the fact, so the device may have
    /// been removed since.
    pub async fn record_emergency_call(
        &self,
        number: &str,
        device: Option<&DeviceId>,
        connected: bool,
    ) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        let extension = sqlx::query(
            "SELECT number FROM extensions \
             WHERE id = (SELECT extension_id FROM devices WHERE username = ?)",
        )
        .bind(device.map(DeviceId::as_str))
        .fetch_optional(&mut *tx)
        .await?;
        // Whatever is stored there must not keep the call out of the record.
        let extension = extension
            .as_ref()
            .map(|row| row.try_get("number").map(String::from_utf8_lossy))
            .transpose()?;
        let device = device.map(DeviceId::as_str);
        let entry = Entry {
            kind: EMERGENCY,
            action: if connected {
                "emergency_call"
            } else {
                "emergency_call_failed"
            },
            who: device.map_or(SYSTEM, |device| ("device", Some(device))),
            extension: extension.as_deref(),
            device,
            number: Some(number),
            ..Entry::default()
        };
        self.write(&mut tx, &entry).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Something about an extension that did not come over the network: from a phone, or without
    /// anyone asking for it.
    pub(super) async fn record_here(
        &self,
        connection: &mut SqliteConnection,
        action: Action,
        extension: &str,
        device: Option<&DeviceId>,
    ) -> Result<(), DbError> {
        let device = device.map(DeviceId::as_str);
        let entry = Entry {
            kind: action.kind(),
            action: action.as_str(),
            who: device.map_or(SYSTEM, |device| ("device", Some(device))),
            extension: Some(extension),
            device,
            ..Entry::default()
        };
        self.write(connection, &entry).await
    }

    /// The newest entries older than `before`, newest first, and whether there are more.
    pub async fn audit(
        &self,
        before: Option<i64>,
        limit: u32,
    ) -> Result<(Vec<AuditEntry>, bool), DbError> {
        let rows = sqlx::query("SELECT * FROM audit WHERE id < ? ORDER BY id DESC LIMIT ?")
            .bind(before.unwrap_or(i64::MAX))
            .bind(i64::from(limit) + 1)
            .fetch_all(&self.pool)
            .await?;
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        let entries = rows.iter().take(limit).map(|row| {
            Ok(AuditEntry {
                id: row.try_get("id")?,
                at: from_unix_seconds(row.try_get("at")?),
                refused: row.try_get::<&str, _>("kind")? == REFUSAL,
                action: row.try_get("action")?,
                who_kind: row.try_get("who_kind")?,
                who_name: row.try_get("who_name")?,
                address: row.try_get("address")?,
                extension: row.try_get("extension")?,
                device: row.try_get("device")?,
                account: row.try_get("account")?,
                number: row.try_get("number")?,
            })
        });
        let entries = entries.collect::<Result<_, sqlx::Error>>()?;
        Ok((entries, rows.len() > limit))
    }

    async fn write(
        &self,
        connection: &mut SqliteConnection,
        entry: &Entry<'_>,
    ) -> Result<(), DbError> {
        sqlx::query(
            "INSERT INTO audit (at, kind, action, who_kind, who_name, address, extension, \
                                device, account, number) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(unix_seconds(SystemTime::now()))
        .bind(entry.kind)
        .bind(entry.action)
        .bind(entry.who.0)
        .bind(entry.who.1)
        .bind(entry.address.map(|address| address.to_string()))
        .bind(entry.extension)
        .bind(entry.device)
        .bind(entry.account)
        .bind(entry.number)
        .execute(&mut *connection)
        .await?;
        let keep = match entry.kind {
            REFUSAL => self.keep.refusals,
            EMERGENCY => self.keep.emergencies,
            SIGN_IN => self.keep.sign_ins,
            VOICEMAIL => self.keep.voicemail,
            _ => self.keep.changes,
        };
        // Finds nothing until there are more than `keep`.
        sqlx::query(
            "DELETE FROM audit WHERE kind = ?1 AND id <= \
             (SELECT id FROM audit WHERE kind = ?1 ORDER BY id DESC LIMIT 1 OFFSET ?2)",
        )
        .bind(entry.kind)
        .bind(keep)
        .execute(&mut *connection)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
impl Caller {
    pub fn admin() -> Self {
        Self {
            who: Who::AdminToken,
            address: IpAddr::from([192, 0, 2, 1]),
            session: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sqlx::Row;

    use super::{
        super::tests::{add, new_code, open, pair},
        *,
    };
    use crate::{
        db::MAX_DEVICES_PER_EXTENSION,
        types::{DisplayName, ExtensionNumber, new_device_id},
    };

    const MINUTE: Duration = Duration::from_secs(60);

    fn number(text: &str) -> ExtensionNumber {
        ExtensionNumber::parse(text).unwrap()
    }

    fn new_name() -> DisplayName {
        DisplayName::parse("New").unwrap()
    }

    /// The action and extension of each entry of one kind, oldest first.
    async fn entries(db: &Db, kind: &str) -> Vec<(String, Option<String>)> {
        sqlx::query("SELECT action, extension FROM audit WHERE kind = ? ORDER BY id")
            .bind(kind)
            .fetch_all(&db.pool)
            .await
            .unwrap()
            .iter()
            .map(|row| (row.get("action"), row.get("extension")))
            .collect()
    }

    #[tokio::test]
    async fn the_newest_entries_are_kept_and_refusals_do_not_push_out_changes() {
        let (_dir, mut db) = open().await;
        db.keep = Keep {
            changes: 3,
            refusals: 2,
            emergencies: 2,
            sign_ins: 2,
            voicemail: 2,
        };
        for extension in ["101", "102", "103", "104"] {
            add(&db, extension).await.unwrap();
        }
        for _ in 0..5 {
            db.record_emergency_call("000", None, false).await.unwrap();
        }
        let address = IpAddr::from([192, 0, 2, 9]);
        for refusal in [Refusal::Pair, Refusal::AdminSignIn, Refusal::DeviceSignIn] {
            for _ in 0..5 {
                db.record_refusal(refusal, address, None).await.unwrap();
            }
        }
        let extensions: Vec<_> = entries(&db, CHANGE)
            .await
            .into_iter()
            .map(|e| e.1)
            .collect();
        assert_eq!(
            extensions,
            ["102", "103", "104"].map(|e| Some(e.to_owned()))
        );
        let refusals = entries(&db, REFUSAL).await;
        assert_eq!(refusals, vec![("device_sign_in".to_owned(), None); 2]);
        // And changes do not push out refusals.
        for _ in 0..5 {
            db.rename_extension(&Caller::admin(), &number("101"), &new_name())
                .await
                .unwrap();
        }
        assert_eq!(entries(&db, REFUSAL).await.len(), 2);
        assert_eq!(entries(&db, CHANGE).await.len(), 3);
        assert_eq!(entries(&db, EMERGENCY).await.len(), 2);
    }

    #[tokio::test]
    async fn an_emergency_call_names_the_phone_and_the_number() {
        let (_dir, db) = open().await;
        let phone = add(&db, "101").await.unwrap();
        let removed = new_device_id();
        for (device, connected) in [(Some(&phone), true), (Some(&removed), false), (None, false)] {
            db.record_emergency_call("112", device, connected)
                .await
                .unwrap();
        }
        let (entries, _) = db.audit(None, 3).await.unwrap();
        let shown: Vec<_> = entries
            .iter()
            .map(|e| {
                assert_eq!((e.number.as_deref(), &e.address), (Some("112"), &None));
                assert!(!e.refused);
                (
                    e.action.as_str(),
                    e.who_kind.as_str(),
                    e.device.as_deref(),
                    e.extension.as_deref(),
                )
            })
            .collect();
        let failed = "emergency_call_failed";
        assert_eq!(
            shown,
            [
                (failed, "system", None, None),
                (failed, "device", Some(removed.as_str()), None),
                (
                    "emergency_call",
                    "device",
                    Some(phone.as_str()),
                    Some("101")
                ),
            ]
        );
    }

    #[tokio::test]
    async fn an_emergency_call_from_a_damaged_extension_is_recorded() {
        let (_dir, db) = open().await;
        let phone = add(&db, "101").await.unwrap();
        sqlx::query("UPDATE extensions SET number = CAST(x'ff31' AS TEXT)")
            .execute(&db.pool)
            .await
            .unwrap();
        db.record_emergency_call("000", Some(&phone), false)
            .await
            .unwrap();
        let (entries, _) = db.audit(None, 1).await.unwrap();
        assert_eq!(entries[0].number.as_deref(), Some("000"));
        assert_eq!(entries[0].extension.as_deref(), Some("\u{fffd}1"));
    }

    #[tokio::test]
    async fn a_change_that_does_not_happen_is_not_recorded() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        for _ in 1..MAX_DEVICES_PER_EXTENSION {
            let code = new_code(&db, "101", MINUTE).await;
            pair(&db, &code).await.unwrap();
        }
        let code = new_code(&db, "101", MINUTE).await;
        let before = entries(&db, CHANGE).await;
        let by = Caller::admin();
        let nobody = new_device_id();
        assert!(pair(&db, &code).await.is_err());
        assert!(add(&db, "101").await.is_err());
        assert!(db.delete_extension(&by, &number("102")).await.is_err());
        assert!(db.delete_device(&by, &nobody).await.is_err());
        assert_eq!(entries(&db, CHANGE).await, before);
    }

    /// No change without an entry either.
    #[tokio::test]
    async fn a_change_that_cannot_be_recorded_does_not_happen() {
        let (_dir, db) = open().await;
        let desk = add(&db, "101").await.unwrap();
        let code = new_code(&db, "101", MINUTE).await;
        let before = db.extensions().await.unwrap().extensions;
        sqlx::query("DROP TABLE audit")
            .execute(&db.pool)
            .await
            .unwrap();
        let by = Caller::admin();
        assert!(add(&db, "102").await.is_err());
        assert!(pair(&db, &code).await.is_err());
        assert!(db.delete_device(&by, &desk).await.is_err());
        assert!(db.delete_extension(&by, &number("101")).await.is_err());
        let renamed = db.rename_extension(&by, &number("101"), &new_name()).await;
        assert!(renamed.is_err());
        assert_eq!(db.extensions().await.unwrap().extensions, before);
    }
}
