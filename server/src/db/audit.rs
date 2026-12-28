//! The record of who changed what, and from where.
//!
//! An entry is written together with the change it describes, so there is never one without the
//! other. Nothing in it is secret.

use std::{
    net::IpAddr,
    time::{Duration, SystemTime},
};

use ::types::{FullNumber, GroupId, OfficeId, ScheduleId, TrunkId};
use serde::Deserialize;
use serde_json::Value;
use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};

use super::{
    Db, DbError,
    changes::Changed,
    connections::{Asking, ConnectionId},
    from_unix_seconds,
    mail::insert_notice,
    unix_seconds,
};
use crate::{
    mail::Letter,
    types::{AccountName, DeviceId, DisplayName, MailAddress, SecretHash},
};

/// In a day. Nobody mistypes a code that often, and whoever stays below needs about a hundred years
/// to guess one.
const GUESSES_WITH_THE_PASSWORD: u32 = 10;
pub(super) const DAY_SECONDS: i64 = 24 * 60 * 60;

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
    /// The server of another system, with the secret of its connection.
    Connection(Asking),
    /// Someone who has not proved anything yet.
    Unknown,
}

impl Who {
    /// Nothing for somebody without one.
    pub fn name(&self) -> &str {
        self.kind_and_name().1.unwrap_or_default()
    }

    /// The kind keeps names apart: an account can be called "unknown", or like a device.
    fn kind_and_name(&self) -> (&'static str, Option<&str>) {
        match self {
            Self::Account(name) => ("account", Some(name.as_str())),
            Self::AdminToken => ("admin-token", None),
            Self::Device(username) => ("device", Some(username.as_str())),
            Self::PairingCode => ("pairing-code", None),
            Self::MailLink => ("mail-link", None),
            Self::Connection(asking) => (CONNECTION, Some(asking.name.as_str())),
            Self::Unknown => ("unknown", None),
        }
    }
}

/// `rusterisk-server` run by hand on the machine.
const COMMAND: (&str, Option<&str>) = ("command", None);
/// Something that nobody asked this service for.
const SYSTEM: (&str, Option<&str>) = ("system", None);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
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
    /// The settings.
    ChangeVoicemail,
    /// Someone opened the link in the test mail.
    ConfirmMail,
    /// The number was given to someone else.
    NewPerson,
    PlayVoicemail,
    MarkVoicemail,
    DeleteVoicemail,
    /// The engine was given a site again with which it had failed.
    TrySiteAgain,
    /// Whatever lets somebody in was taken out of an older copy.
    Restored,
    AddOffice,
    ChangeOffice,
    RenameOffice,
    RemoveOffice,
    /// In which office they stand.
    PlaceDeskPhones,
    AddLine,
    ChangeLine,
    /// Nobody has to confirm that.
    RenameLine,
    RemoveLine,
    /// Who is rung when emergency services call back.
    SetEmergencyRoute,
    RemoveEmergencyRoute,
    /// Somebody says that they have tried it with a call to a mobile phone.
    ProveLine,
    /// Nobody has to confirm that either.
    TakeBackProof,
    OrderLines,
    /// What can be called, and for how long.
    ChangeLimits,
    /// The same for one extension, and the number that it shows.
    ChangeOutside,
    /// Numbers of the public network.
    AddNumbers,
    ChangeNumbers,
    /// The same as with the name of a line.
    RenameNumber,
    RemoveNumbers,
    AddGroup,
    ChangeGroup,
    RemoveGroup,
    AddHours,
    ChangeHours,
    RemoveHours,
    /// How long an extension rings, and where a call goes then.
    ChangeUnanswered,
    /// Somebody can call with a page in a browser.
    AllowBrowser,
    /// And no longer.
    EndBrowser,
    /// Where such pages can be from.
    AddOrigin,
    RemoveOrigin,
    /// Another system can talk to this API.
    AddConnection,
    NewConnectionSecret,
    RemoveConnection,
    /// An extension belongs to a connection, or no longer.
    HandOver,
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
            Self::TrySiteAgain => "try_site_again",
            Self::Restored => "restored",
            Self::AddOffice => "add_office",
            Self::ChangeOffice => "change_office",
            Self::RenameOffice => "rename_office",
            Self::RemoveOffice => "remove_office",
            Self::PlaceDeskPhones => "place_desk_phones",
            Self::AddLine => "add_line",
            Self::ChangeLine => "change_line",
            Self::RenameLine => "rename_line",
            Self::RemoveLine => "remove_line",
            Self::SetEmergencyRoute => "set_emergency_route",
            Self::RemoveEmergencyRoute => "remove_emergency_route",
            Self::ProveLine => "prove_line",
            Self::TakeBackProof => "take_back_proof",
            Self::OrderLines => "order_lines",
            Self::ChangeLimits => "change_limits",
            Self::ChangeOutside => "change_outside",
            Self::AddNumbers => "add_numbers",
            Self::ChangeNumbers => "change_numbers",
            Self::RenameNumber => "rename_number",
            Self::RemoveNumbers => "remove_numbers",
            Self::AddGroup => "add_group",
            Self::ChangeGroup => "change_group",
            Self::RemoveGroup => "remove_group",
            Self::AddHours => "add_hours",
            Self::ChangeHours => "change_hours",
            Self::RemoveHours => "remove_hours",
            Self::ChangeUnanswered => "change_unanswered",
            Self::AllowBrowser => "allow_browser",
            Self::EndBrowser => "end_browser",
            Self::AddOrigin => "add_origin",
            Self::RemoveOrigin => "remove_origin",
            Self::AddConnection => "add_connection",
            Self::NewConnectionSecret => "new_connection_secret",
            Self::RemoveConnection => "remove_connection",
            Self::HandOver => "hand_over",
        }
    }

    /// Somebody gets a phone, or an extension.
    pub fn is_about_a_newcomer(self) -> bool {
        matches!(
            self,
            Self::CreateExtension
                | Self::AddDeskPhone
                | Self::OfferPairing
                | Self::NewPerson
                | Self::AllowBrowser
        )
    }

    /// People sign in and listen to messages every day, and that must not push out what they
    /// changed. Whatever always needs a confirmation is counted apart too, see `record_changed`.
    fn kind(self) -> &'static str {
        match self {
            Self::SignIn => SIGN_IN,
            Self::AddOffice
            | Self::ChangeOffice
            | Self::RemoveOffice
            | Self::PlaceDeskPhones
            | Self::AddLine
            | Self::ChangeLine
            | Self::RemoveLine
            | Self::SetEmergencyRoute
            | Self::RemoveEmergencyRoute
            | Self::ProveLine
            | Self::OrderLines
            | Self::ChangeLimits
            | Self::ChangeOutside
            | Self::AddNumbers
            | Self::ChangeNumbers
            | Self::RemoveNumbers
            | Self::AddOrigin
            | Self::RemoveOrigin
            | Self::AddConnection
            | Self::NewConnectionSecret => LINE,
            Self::PlayVoicemail | Self::MarkVoicemail | Self::DeleteVoicemail => VOICEMAIL,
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
    /// With the secret of a connection of another system.
    ConnectionSignIn,
    /// The same, with the right secret from outside the networks of its connection. Someone else
    /// may have it.
    ConnectionElsewhere,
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
            Self::ConnectionSignIn => "connection_sign_in",
            Self::ConnectionElsewhere => "connection_elsewhere",
        }
    }

    /// Whether it takes a password or a session to get this far. A flood of what anyone can cause
    /// must not hide these.
    pub fn is_serious(self) -> bool {
        matches!(
            self,
            Self::SecondFactor | Self::Confirm | Self::ConnectionElsewhere
        )
    }

    fn kind(self) -> &'static str {
        if self.is_serious() {
            SERIOUS_REFUSAL
        } else {
            REFUSAL
        }
    }
}

/// Someone tried to reach emergency services, as the engine says it.
pub(super) struct EmergencyCall<'a> {
    /// `None` if nobody was signed in there.
    pub device: Option<&'a DeviceId>,
    pub address: Option<IpAddr>,
    pub number: Option<&'a str>,
    pub outcome: Outcome,
    pub counted: Option<Counted>,
}

/// When a call to emergency services was, and what the engine has counted before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counted {
    /// `None` if nobody knows. Then it was before the entry was written.
    pub at: Option<SystemTime>,
    /// Calls of the same caller that have no entry.
    pub more: u32,
    /// How many of those had reached a line.
    pub more_tried: u32,
    /// Calls that were answered, and have no entry that says so. They can have one for their line,
    /// so they are no part of `more`.
    pub more_connected: u32,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Outcome {
    /// It goes to a line now. There can be more than one of these for one call.
    Tried,
    Connected,
    /// There was no line to try.
    Failed,
    /// This server cannot read what the engine says about it. The journal has that.
    Unknown,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Tried => "emergency_call_tried",
            Self::Connected => "emergency_call",
            Self::Failed => "emergency_call_failed",
            Self::Unknown => "emergency_call_unread",
        }
    }
}

/// How many of the newest entries are kept. Each kind is counted apart: anyone can cause refusals,
/// and any phone can call an emergency number, so they must not push out the changes.
#[derive(Debug, Clone, Copy)]
pub(super) struct Keep {
    pub changes: u32,
    pub refusals: u32,
    pub serious_refusals: u32,
    pub emergencies: u32,
    pub sign_ins: u32,
    pub voicemail: u32,
    pub lines: u32,
    /// Of the engine's journal: calls, and as many uses of lines.
    pub journal: u32,
    pub journal_emergencies: u32,
    /// Of how many stores of how many engines is it known what was saved.
    pub journals_seen: u32,
}

impl Default for Keep {
    fn default() -> Self {
        Self {
            changes: 10_000,
            refusals: 1_000,
            serious_refusals: 1_000,
            emergencies: 1_000,
            sign_ins: 1_000,
            voicemail: 10_000,
            lines: 10_000,
            journal: 500_000,
            journal_emergencies: 50_000,
            journals_seen: 1_000,
        }
    }
}

const CHANGE: &str = "change";
const REFUSAL: &str = "refusal";
const SERIOUS_REFUSAL: &str = "serious-refusal";
const EMERGENCY: &str = "emergency";
const SIGN_IN: &str = "sign-in";
const VOICEMAIL: &str = "voicemail";
/// Confirmed changes to lines, and to all that they need.
const LINE: &str = "line";

/// The kind of who it was, if it was another system.
const CONNECTION: &str = "connection";

/// Everything but who and what is only there when it applies.
#[derive(Default)]
struct Entry<'a> {
    /// `None` is now.
    at: Option<SystemTime>,
    kind: &'static str,
    action: &'static str,
    who: (&'static str, Option<&'a str>),
    address: Option<IpAddr>,
    extension: Option<&'a str>,
    device: Option<&'a str>,
    account: Option<&'a str>,
    /// Its ID, and its name before this change.
    group: Option<(GroupId, &'a str)>,
    /// The same.
    hours: Option<(ScheduleId, &'a str)>,
    /// The same.
    line: Option<(TrunkId, &'a str)>,
    office: Option<(OfficeId, &'a str)>,
    changed: Option<&'a Changed>,
    numbers: Option<&'a str>,
    number: Option<&'a str>,
    counted: Option<Counted>,
}

/// Which entries somebody asks for, if not for all.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Only {
    /// All about calls to emergency services, also those that nobody could read.
    Emergencies,
}

/// If a time is further ahead than this, the clock was wrong then or is wrong now.
const CLOCKS_DIFFER: Duration = Duration::from_secs(60);

/// The latest time that an entry can have, unless a clock is wrong.
pub(super) fn latest() -> i64 {
    unix_seconds(SystemTime::now() + CLOCKS_DIFFER)
}

/// An entry as it is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEntry {
    pub id: i64,
    pub at: SystemTime,
    /// `at` is still to come. If this is false, nobody has noticed anything.
    pub clock_wrong: bool,
    pub refused: bool,
    pub action: String,
    pub who_kind: String,
    pub who_name: Option<String>,
    pub address: Option<String>,
    pub extension: Option<String>,
    pub device: Option<String>,
    pub account: Option<String>,
    pub office: Option<String>,
    pub office_id: Option<i64>,
    pub group: Option<String>,
    pub group_id: Option<i64>,
    pub hours: Option<String>,
    pub hours_id: Option<i64>,
    pub line: Option<String>,
    pub line_id: Option<i64>,
    /// Only for confirmed changes.
    pub changes: Option<Value>,
    /// Our numbers that this is about, as text. Of many, only the first five.
    pub numbers: Option<String>,
    /// An emergency number.
    pub number: Option<String>,
    /// Only for calls to emergency services.
    pub counted: Option<Counted>,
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

    /// The same for a group.
    pub(super) async fn record_group(
        &self,
        connection: &mut SqliteConnection,
        by: &Caller,
        action: Action,
        id: GroupId,
        name: &str,
    ) -> Result<(), DbError> {
        let entry = Entry {
            kind: action.kind(),
            action: action.as_str(),
            who: by.who.kind_and_name(),
            address: Some(by.address),
            group: Some((id, name)),
            ..Entry::default()
        };
        self.write(connection, &entry).await
    }

    /// The same for hours.
    pub(super) async fn record_hours(
        &self,
        connection: &mut SqliteConnection,
        by: &Caller,
        action: Action,
        id: ScheduleId,
        name: &str,
    ) -> Result<(), DbError> {
        let entry = Entry {
            kind: action.kind(),
            action: action.as_str(),
            who: by.who.kind_and_name(),
            address: Some(by.address),
            hours: Some((id, name)),
            ..Entry::default()
        };
        self.write(connection, &entry).await
    }

    /// The same for a line, if nobody had to confirm it.
    pub(super) async fn record_line(
        &self,
        connection: &mut SqliteConnection,
        by: &Caller,
        action: Action,
        id: TrunkId,
        name: &str,
    ) -> Result<(), DbError> {
        let entry = Entry {
            kind: action.kind(),
            action: action.as_str(),
            who: by.who.kind_and_name(),
            address: Some(by.address),
            line: Some((id, name)),
            ..Entry::default()
        };
        self.write(connection, &entry).await
    }

    /// The same for one of our numbers.
    pub(super) async fn record_number(
        &self,
        connection: &mut SqliteConnection,
        by: &Caller,
        action: Action,
        number: &FullNumber,
    ) -> Result<(), DbError> {
        let entry = Entry {
            kind: action.kind(),
            action: action.as_str(),
            who: by.who.kind_and_name(),
            address: Some(by.address),
            numbers: Some(number.as_str()),
            ..Entry::default()
        };
        self.write(connection, &entry).await
    }

    /// The same for an office.
    pub(super) async fn record_office(
        &self,
        connection: &mut SqliteConnection,
        by: &Caller,
        action: Action,
        id: OfficeId,
        name: &str,
    ) -> Result<(), DbError> {
        let entry = Entry {
            kind: action.kind(),
            action: action.as_str(),
            who: by.who.kind_and_name(),
            address: Some(by.address),
            office: Some((id, name)),
            ..Entry::default()
        };
        self.write(connection, &entry).await
    }

    /// The same for what can need a confirmation. Whatever has needed one is counted apart, because
    /// somebody could make many changes without one to hide it.
    pub(super) async fn record_changed(
        &self,
        connection: &mut SqliteConnection,
        by: &Caller,
        changed: &Changed,
    ) -> Result<(), DbError> {
        let numbers = changed.some_numbers();
        let entry = Entry {
            kind: if changed.needs_confirmation {
                LINE
            } else {
                changed.action.kind()
            },
            action: changed.action.as_str(),
            who: by.who.kind_and_name(),
            address: Some(by.address),
            extension: changed.extension.as_ref().map(|(number, _)| &**number),
            device: changed.device.as_ref().map(DeviceId::as_str),
            line: changed.line.as_ref().map(|line| (line.id, &*line.name)),
            office: changed.office.as_ref().map(|(id, name)| (*id, &**name)),
            changed: Some(changed),
            numbers: numbers.as_deref(),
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
            kind: refusal.kind(),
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

    /// The right secret of this connection has come from outside its networks. Its name is in the
    /// entry, because it has been proved.
    pub async fn record_secret_elsewhere(
        &self,
        name: &DisplayName,
        address: IpAddr,
    ) -> Result<(), DbError> {
        let refusal = Refusal::ConnectionElsewhere;
        let entry = Entry {
            kind: refusal.kind(),
            action: refusal.as_str(),
            who: (CONNECTION, Some(name.as_str())),
            address: Some(address),
            ..Entry::default()
        };
        let mut tx = self.begin().await?;
        self.write(&mut tx, &entry).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Whether nobody was told for a day that the secret of this connection has come from outside
    /// its networks. If so, this mail is in line afterwards.
    pub async fn warn_of_elsewhere(
        &self,
        connection: ConnectionId,
        mail: Option<(&MailAddress, Letter)>,
    ) -> Result<bool, DbError> {
        let now = unix_seconds(SystemTime::now());
        let mut tx = self.begin().await?;
        let is_due = sqlx::query(
            "INSERT INTO warned (word, about, at) VALUES (?1, ?2, ?3) \
             ON CONFLICT (word) DO UPDATE SET at = ?3 WHERE at NOT BETWEEN ?3 - ?4 AND ?3",
        )
        .bind(format!("secret_elsewhere_{}", connection.0))
        .bind(connection.0)
        .bind(now)
        .bind(DAY_SECONDS)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            > 0;
        if is_due {
            if let Some((to, letter)) = mail {
                insert_notice(&mut tx, to, &letter).await?;
            }
            tx.commit().await?;
        }
        Ok(is_due)
    }

    /// Whether somebody has had the right password for this account and a wrong second factor many
    /// times today, and nobody was told for a day. If so, this mail is in line afterwards.
    pub async fn warn_of_guesses(
        &self,
        account: &AccountName,
        mail: Option<(&MailAddress, Letter)>,
    ) -> Result<bool, DbError> {
        let now = unix_seconds(SystemTime::now());
        let mut tx = self.begin().await?;
        let is_due = sqlx::query(
            "UPDATE accounts SET warned_at = ?1 \
             WHERE name = ?2 AND ifnull(warned_at, 0) NOT BETWEEN ?1 - ?3 AND ?1 \
             AND (SELECT count(*) FROM audit WHERE kind = ?4 AND action = ?5 AND account = ?2 \
                  AND at > ?1 - ?3) >= ?6",
        )
        .bind(now)
        .bind(account.as_str())
        .bind(DAY_SECONDS)
        .bind(SERIOUS_REFUSAL)
        .bind(Refusal::SecondFactor.as_str())
        .bind(GUESSES_WITH_THE_PASSWORD)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            > 0;
        if is_due {
            if let Some((to, letter)) = mail {
                insert_notice(&mut tx, to, &letter).await?;
            }
            tx.commit().await?;
        }
        Ok(is_due)
    }

    /// The engine says afterwards what a phone has tried, so it may have been removed since.
    pub(super) async fn record_emergency_call(
        &self,
        connection: &mut SqliteConnection,
        at: SystemTime,
        call: EmergencyCall<'_>,
    ) -> Result<(), DbError> {
        let device = call.device.map(DeviceId::as_str);
        let extension = sqlx::query(
            "SELECT number FROM extensions \
             WHERE id = (SELECT extension_id FROM devices WHERE username = ?)",
        )
        .bind(device)
        .fetch_optional(&mut *connection)
        .await?;
        // Whatever is stored there must not keep the call out of the record.
        let extension = extension
            .as_ref()
            .map(|row| row.try_get("number").map(String::from_utf8_lossy))
            .transpose()?;
        let entry = Entry {
            at: Some(at),
            kind: EMERGENCY,
            action: call.outcome.as_str(),
            who: match device {
                Some(device) => ("device", Some(device)),
                None => Who::Unknown.kind_and_name(),
            },
            address: call.address,
            extension: extension.as_deref(),
            device,
            number: call.number,
            counted: call.counted,
            ..Entry::default()
        };
        self.write(connection, &entry).await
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
        only: Option<Only>,
        before: Option<i64>,
        limit: u32,
    ) -> Result<(Vec<AuditEntry>, bool), DbError> {
        let query = match only {
            None => "SELECT * FROM audit WHERE id < ? ORDER BY id DESC LIMIT ?",
            Some(Only::Emergencies) => {
                "SELECT * FROM audit WHERE kind = 'emergency' AND id < ? ORDER BY id DESC LIMIT ?"
            }
        };
        let rows = sqlx::query(query)
            .bind(before.unwrap_or(i64::MAX))
            .bind(i64::from(limit) + 1)
            .fetch_all(&self.pool)
            .await?;
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        let latest = latest();
        let entries = rows.iter().take(limit).map(|row| {
            let at = row.try_get("at")?;
            Ok(AuditEntry {
                id: row.try_get("id")?,
                at: from_unix_seconds(at),
                clock_wrong: at > latest,
                refused: [REFUSAL, SERIOUS_REFUSAL].contains(&row.try_get("kind")?),
                action: row.try_get("action")?,
                who_kind: row.try_get("who_kind")?,
                who_name: row.try_get("who_name")?,
                address: row.try_get("address")?,
                extension: row.try_get("extension")?,
                device: row.try_get("device")?,
                account: row.try_get("account")?,
                office: row.try_get("office")?,
                office_id: row.try_get("office_id")?,
                group: row.try_get("group_name")?,
                group_id: row.try_get("group_id")?,
                hours: row.try_get("hours")?,
                hours_id: row.try_get("hours_id")?,
                line: row.try_get("line")?,
                line_id: row.try_get("line_id")?,
                changes: changes(row)?,
                numbers: row.try_get("numbers")?,
                number: row.try_get("number")?,
                counted: counted(row)?,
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
        // The page tells them apart by the name, and `Only` by the kind.
        debug_assert_eq!(
            entry.kind == EMERGENCY,
            entry.action.starts_with("emergency_")
        );
        let changes = entry.changed.and_then(Changed::to_json);
        sqlx::query(
            "INSERT INTO audit (at, kind, action, who_kind, who_name, address, extension, \
                                device, account, office, office_id, group_name, group_id, hours, \
                                hours_id, line, line_id, changes, numbers, number, called_at, \
                                more, more_tried, more_connected) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(unix_seconds(entry.at.unwrap_or_else(SystemTime::now)))
        .bind(entry.kind)
        .bind(entry.action)
        .bind(entry.who.0)
        .bind(entry.who.1)
        .bind(entry.address.map(|address| address.to_string()))
        .bind(entry.extension)
        .bind(entry.device)
        .bind(entry.account)
        .bind(entry.office.map(|(_, name)| name))
        .bind(entry.office.map(|(id, _)| id.0))
        .bind(entry.group.map(|(_, name)| name))
        .bind(entry.group.map(|(id, _)| id.0))
        .bind(entry.hours.map(|(_, name)| name))
        .bind(entry.hours.map(|(id, _)| id.0))
        .bind(entry.line.map(|(_, name)| name))
        .bind(entry.line.map(|(id, _)| id.0))
        .bind(changes)
        .bind(entry.numbers)
        .bind(entry.number)
        .bind(entry.counted.and_then(|call| call.at).map(unix_seconds))
        .bind(entry.counted.map(|call| call.more))
        .bind(entry.counted.map(|call| call.more_tried))
        .bind(entry.counted.map(|call| call.more_connected))
        .execute(&mut *connection)
        .await?;
        let keep = match entry.kind {
            REFUSAL => self.keep.refusals,
            SERIOUS_REFUSAL => self.keep.serious_refusals,
            EMERGENCY => self.keep.emergencies,
            SIGN_IN => self.keep.sign_ins,
            VOICEMAIL => self.keep.voicemail,
            LINE => self.keep.lines,
            _ => self.keep.changes,
        };
        // Finds nothing until there are more than `keep`. What other systems do is counted apart
        // from what everybody else does, so that neither pushes out the other. Of calls to
        // emergency services, the first and the last one stay as well: of each phone, of all
        // phones together that were not in the database, of all that have not signed in, and of
        // those that nobody could read.
        sqlx::query(
            "WITH callers AS (SELECT min(id) AS first, max(id) AS last FROM audit WHERE kind = ?3 \
             GROUP BY iif(device IS NULL OR extension IS NOT NULL, device, ''), action = ?4) \
             DELETE FROM audit WHERE kind = ?1 AND (who_kind = 'connection') = ?5 AND id <= \
             (SELECT id FROM audit WHERE kind = ?1 AND (who_kind = 'connection') = ?5 \
             ORDER BY id DESC LIMIT 1 OFFSET ?2) \
             AND (kind <> ?3 OR id NOT IN \
             (SELECT first FROM callers UNION ALL SELECT last FROM callers))",
        )
        .bind(entry.kind)
        .bind(keep)
        .bind(EMERGENCY)
        .bind(Outcome::Unknown.as_str())
        .bind(entry.who.0 == CONNECTION)
        .execute(&mut *connection)
        .await?;
        Ok(())
    }
}

/// Nothing if it makes no sense, as after a change by hand.
fn changes(row: &SqliteRow) -> Result<Option<Value>, sqlx::Error> {
    let changes: Option<String> = row.try_get("changes")?;
    Ok(changes.and_then(|changes| serde_json::from_str(&changes).ok()))
}

fn counted(row: &SqliteRow) -> Result<Option<Counted>, sqlx::Error> {
    let (Some(more), Some(more_tried), Some(more_connected)) = (
        row.try_get("more")?,
        row.try_get("more_tried")?,
        row.try_get("more_connected")?,
    ) else {
        return Ok(None);
    };
    let at: Option<i64> = row.try_get("called_at")?;
    Ok(Some(Counted {
        at: at.map(from_unix_seconds),
        more,
        more_tried,
        more_connected,
    }))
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
    use sqlx::Row;

    use super::{
        super::{
            connections::ConnectionId,
            tests::{add, new_code, open, pair},
        },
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
            serious_refusals: 3,
            emergencies: 2,
            sign_ins: 2,
            voicemail: 2,
            ..Keep::default()
        };
        for extension in ["101", "102", "103", "104"] {
            add(&db, extension).await.unwrap();
        }
        for _ in 0..5 {
            let call = EmergencyCall {
                device: None,
                address: None,
                number: Some("000"),
                outcome: Outcome::Failed,
                counted: None,
            };
            let mut tx = db.begin().await.unwrap();
            let recorded = db.record_emergency_call(&mut tx, SystemTime::now(), call);
            recorded.await.unwrap();
            tx.commit().await.unwrap();
        }
        let address = IpAddr::from([192, 0, 2, 9]);
        let serious = [Refusal::SecondFactor, Refusal::Confirm];
        let by_strangers = [Refusal::Pair, Refusal::AdminSignIn, Refusal::DeviceSignIn];
        for refusal in serious.into_iter().chain(by_strangers) {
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
        let refusals = entries(&db, SERIOUS_REFUSAL).await;
        assert_eq!(refusals, vec![("confirm".to_owned(), None); 3]);
        let (shown, _) = db.audit(None, None, 5).await.unwrap();
        assert!(shown.iter().all(|entry| entry.refused), "{shown:?}");
        // And changes do not push out refusals.
        for _ in 0..5 {
            db.rename_extension(&Caller::admin(), &number("101"), &new_name())
                .await
                .unwrap();
        }
        assert_eq!(entries(&db, REFUSAL).await.len(), 2);
        assert_eq!(entries(&db, CHANGE).await.len(), 3);
        // The two newest ones, and the first one.
        assert_eq!(entries(&db, EMERGENCY).await.len(), 3);
    }

    /// Who did each thing about messages, oldest first.
    async fn listeners(db: &Db) -> Vec<String> {
        sqlx::query("SELECT who_kind FROM audit WHERE kind = ? ORDER BY id")
            .bind(VOICEMAIL)
            .fetch_all(&db.pool)
            .await
            .unwrap()
            .iter()
            .map(|row| row.get("who_kind"))
            .collect()
    }

    /// Somebody hears a message of 101 so many times.
    async fn hears(db: &Db, by: &Caller, times: usize) {
        for _ in 0..times {
            let mut tx = db.begin().await.unwrap();
            db.record(&mut tx, by, Action::PlayVoicemail, "101", None)
                .await
                .unwrap();
            tx.commit().await.unwrap();
        }
    }

    #[tokio::test]
    async fn what_another_system_does_pushes_out_nothing_that_somebody_else_has_done() {
        let (_dir, mut db) = open().await;
        db.keep = Keep {
            voicemail: 2,
            ..Keep::default()
        };
        add(&db, "101").await.unwrap();
        let system = Caller {
            who: Who::Connection(Asking {
                id: ConnectionId(1),
                name: DisplayName::parse("Another system").unwrap(),
                secret: SecretHash::of("a secret"),
                hears_messages: true,
            }),
            ..Caller::admin()
        };
        hears(&db, &Caller::admin(), 2).await;
        hears(&db, &system, 5).await;
        let admin = "admin-token";
        let heard = listeners(&db).await;
        assert_eq!(heard, [admin, admin, CONNECTION, CONNECTION]);
        // And the other way around.
        hears(&db, &Caller::admin(), 5).await;
        let heard = listeners(&db).await;
        assert_eq!(heard, [CONNECTION, CONNECTION, admin, admin]);
        // Nothing else was counted with them.
        assert_eq!(entries(&db, CHANGE).await.len(), 1);
    }

    #[tokio::test]
    async fn an_entry_with_a_time_that_is_still_to_come_says_that_a_clock_is_wrong() {
        let (_dir, db) = open().await;
        let now = SystemTime::now();
        for (ahead, is_wrong) in [(0, false), (30, false), (600, true)] {
            let at = now + Duration::from_secs(ahead);
            let call = EmergencyCall {
                device: None,
                address: None,
                number: None,
                outcome: Outcome::Failed,
                // It comes from the same clock, so it does not count, even if it has gone by.
                counted: Some(Counted {
                    at: Some(now - MINUTE),
                    more: 0,
                    more_tried: 0,
                    more_connected: 0,
                }),
            };
            let mut tx = db.begin().await.unwrap();
            let recorded = db.record_emergency_call(&mut tx, at, call);
            recorded.await.unwrap();
            tx.commit().await.unwrap();
            let newest = db.audit(None, None, 1).await.unwrap().0.remove(0);
            assert_eq!(newest.clock_wrong, is_wrong, "{ahead}");
            assert_eq!(
                unix_seconds(newest.at),
                unix_seconds(at),
                "it is not changed"
            );
        }

        // What the server itself has written down, with a clock that has been set right since.
        add(&db, "101").await.unwrap();
        let newest = async || db.audit(None, None, 1).await.unwrap().0.remove(0);
        assert!(!newest().await.clock_wrong);
        sqlx::query("UPDATE audit SET at = at + 600")
            .execute(&db.pool)
            .await
            .unwrap();
        assert!(newest().await.clock_wrong);
    }

    #[tokio::test]
    async fn only_the_calls_to_emergency_services_can_be_asked_for() {
        let (_dir, db) = open().await;
        let phone = add(&db, "101").await.unwrap();
        let address = IpAddr::from([192, 0, 2, 9]);
        let calls = [
            Outcome::Tried,
            Outcome::Connected,
            Outcome::Failed,
            Outcome::Unknown,
        ];
        for outcome in calls {
            let call = EmergencyCall {
                device: Some(&phone),
                address: None,
                number: None,
                outcome,
                counted: None,
            };
            let mut tx = db.begin().await.unwrap();
            let recorded = db.record_emergency_call(&mut tx, SystemTime::now(), call);
            recorded.await.unwrap();
            tx.commit().await.unwrap();
            let refused = db.record_refusal(Refusal::Pair, address, None);
            refused.await.unwrap();
        }
        let (all, _) = db.audit(None, None, 100).await.unwrap();
        let expected: Vec<_> = all
            .into_iter()
            .filter(|entry| entry.action.starts_with("emergency_"))
            .collect();
        assert_eq!(expected.len(), calls.len());

        let only = async |before, limit| {
            let found = db.audit(Some(Only::Emergencies), before, limit);
            found.await.unwrap()
        };
        // There are other entries before the first one, and they are not `more` of these.
        assert_eq!(only(None, 4).await, (expected.clone(), false));
        assert_eq!(only(None, 3).await, (expected[..3].to_vec(), true));
        let before = Some(expected[2].id);
        assert_eq!(only(before, 1).await, (expected[3..].to_vec(), false));
    }

    /// However often somebody else calls, the record says that this phone has called as well.
    #[tokio::test]
    async fn the_first_and_the_last_call_for_help_of_each_phone_stay() {
        let (_dir, mut db) = open().await;
        db.keep = Keep {
            emergencies: 2,
            ..Keep::default()
        };
        let phones = [
            add(&db, "101").await.unwrap(),
            add(&db, "102").await.unwrap(),
        ];
        let before = db.audit(None, None, 100).await.unwrap().0.len();
        let calls = async |device: Option<&DeviceId>, outcome, times| {
            for _ in 0..times {
                let call = EmergencyCall {
                    device,
                    address: None,
                    number: Some("000"),
                    outcome,
                    counted: None,
                };
                let mut tx = db.begin().await.unwrap();
                // The time says nothing about what stays, because a clock can be wrong.
                let at = SystemTime::UNIX_EPOCH;
                let recorded = db.record_emergency_call(&mut tx, at, call);
                recorded.await.unwrap();
                tx.commit().await.unwrap();
            }
        };
        let left = async || {
            let (all, _) = db.audit(None, None, 100).await.unwrap();
            let calls = all.iter().filter(|entry| entry.number.is_some());
            let offset = i64::try_from(before).unwrap();
            let calls: Vec<_> = calls.map(|entry| entry.id - offset).collect();
            assert_eq!(all.len(), calls.len() + before, "nothing else has gone");
            calls
        };
        calls(Some(&phones[0]), Outcome::Tried, 3).await;
        calls(None, Outcome::Failed, 3).await;
        calls(None, Outcome::Unknown, 3).await;
        calls(Some(&phones[1]), Outcome::Tried, 5).await;
        // The newest two are 14 and 13.
        assert_eq!(left().await, [14, 13, 10, 9, 7, 6, 4, 3, 1]);
        // Phones that are not in the database count as one, whatever the engine calls them.
        for _ in 0..9 {
            calls(Some(&new_device_id()), Outcome::Tried, 1).await;
        }
        assert_eq!(left().await, [23, 22, 15, 14, 10, 9, 7, 6, 4, 3, 1]);
    }

    /// Otherwise only somebody who reads the record would know that a password is in other hands.
    #[tokio::test]
    async fn guesses_with_the_right_password_are_mailed_once_a_day() {
        let (_dir, db) = open().await;
        let names = ["alice", "bob"].map(|name| AccountName::parse(name).unwrap());
        for name in &names {
            sqlx::query("INSERT INTO accounts (id, name, created_at) VALUES (?1, ?1, 0)")
                .bind(name.as_str())
                .execute(&db.pool)
                .await
                .unwrap();
        }
        let [alice, bob] = &names;
        let letter = || Letter {
            subject: "Guesses".into(),
            text: "Text".into(),
            recording: None,
        };
        let to = MailAddress::parse("sam@office.example").unwrap();
        let address = IpAddr::from([192, 0, 2, 9]);
        let guess = async |refusal, account| {
            let recorded = db.record_refusal(refusal, address, Some(account));
            recorded.await.unwrap();
            let mail = Some((&to, letter()));
            db.warn_of_guesses(account, mail).await.unwrap()
        };
        for _ in 0..20 {
            assert!(!guess(Refusal::SignIn, alice).await, "no right password");
        }
        for day in 1..=2_i64 {
            for guesses in 1..=25 {
                let is_mailed = guess(Refusal::SecondFactor, alice).await;
                assert_eq!(is_mailed, guesses == GUESSES_WITH_THE_PASSWORD, "{guesses}");
            }
            assert!(!guess(Refusal::SecondFactor, bob).await, "another account");
            let mails = sqlx::query("SELECT id FROM mail_notices");
            let mails = mails.fetch_all(&db.pool).await.unwrap();
            assert_eq!(i64::try_from(mails.len()), Ok(day));
            let a_day_goes_by = "UPDATE audit SET at = at - 86401; \
                                 UPDATE accounts SET warned_at = warned_at - 86401";
            let done = sqlx::raw_sql(a_day_goes_by).execute(&db.pool);
            done.await.unwrap();
        }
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
        let before = db.stored().await.unwrap().extensions;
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
        assert_eq!(db.stored().await.unwrap().extensions, before);
    }
}
