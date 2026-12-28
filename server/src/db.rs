//! The database. All SQL is in this module and in `migrations/`, and every value is a bound
//! parameter. Moving to another database should change nothing else.

use std::{
    fs::{OpenOptions, Permissions},
    io,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use ::types::{FullNumber, OfficeId};
use link::Broken;
use sqlx::{
    ConnectOptions, Connection as _, Row, Sqlite, SqliteConnection, SqlitePool, Transaction,
    migrate::{MigrateError, Migrator},
    sqlite::{
        SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow, SqliteSynchronous,
    },
};
use thiserror::Error;
use tokio::time::{Instant, sleep, timeout};
use tracing::error;

use crate::{
    signin::vault::Vault,
    site::{self, MINUTES_OF, SHOWN_BY},
    types::{
        DeviceId, DeviceKind, DeviceName, DisplayName, ExtensionId, ExtensionNumber, KeyHash,
        Platform, PushTarget, RingSeconds, SecretHash, SipDigest, kind_name, kind_named,
    },
};

mod accounts;
mod audit;
mod browsers;
mod changes;
mod connections;
mod files;
mod groups;
mod hours;
mod journal;
mod lines;
mod mail;
mod newcomers;
mod numbers;
mod offices;
mod outside;
mod proof;
mod push;
mod restored;
mod routes;
mod sent;
mod spent;
mod voicemail;

pub use self::{
    accounts::{
        DamagedAccount, ListedAccount, NewAuthenticator, NewSession, Proof, SecondFactor, Session,
        SetUp, SetupFor, StoredAccount,
    },
    audit::{Action, AuditEntry, Caller, Counted, Only, Refusal, Who},
    browsers::PageAddress,
    changes::{Change, Changed, Field, LineIs, Made, NewPort, Saved, What},
    connections::{
        Asking, CONNECTIONS, Connection, ConnectionId, ConnectionSecret, NETWORKS_PER_CONNECTION,
        NewConnection, NumberRange, Rights, SECRET_MARK,
    },
    files::{Followed, Found, FoundMessage, NEARLY_FULL, Task},
    groups::{GoesTo, Group, GroupChange, NewGroup, Taken, Then, Use, User, Uses, Why},
    hours::{Hours, HoursError, HoursPlan, NamedDay, WeekOpening},
    journal::{JournalEntry, Seen},
    lines::{
        Limits, Line, LineChange, LineError, LineRules, LineSignIn, NewLine, NewSignIn,
        NobodyRings, Number, NumberGoesTo, NumberTarget, Place, Provider, WhenClosed,
        WhenClosedGoesTo, Word, are_calls, are_networks,
    },
    mail::{Claim, DueMail, DueNotice, Patience},
    newcomers::{DeskPhone, Newcomer},
    numbers::{NUMBERS_AT_ONCE, NewNumber, NewNumbers, NumbersChange},
    offices::{NewOffice, Office, OfficeChange, OfficeError, are_office_networks},
    outside::Outside,
    proof::Proven,
    push::Sleeper,
    restored::{Recipient, Restored},
    routes::{CallsNow, Emergency, EndsCalls, EngineSays, NoRoute, PhonesAt, WhyNoRoute},
    sent::{Removed, RouteRemoved},
    spent::{Spent, Whose},
    voicemail::{
        ConfirmTarget, LinkedMessage, MailOptions, Message, MessagePlace, NewLink, Owner,
        VoicemailChange, VoicemailSettings, Wanted,
    },
};
use self::{
    audit::Keep,
    browsers::{read_browsers, read_origins},
    groups::{nobody_uses_extension, read_groups, seconds_from, then_from},
    hours::read_hours,
    lines::{read_limits, read_lines, read_numbers},
    offices::read_offices,
};

static MIGRATIONS: Migrator = sqlx::migrate!();

/// The migrations that a release has carried, each with the SHA-384 of its file in hex. A database
/// out there has run exactly these files, so from then on they stay as they are and what changes
/// goes into a new file. Until the first release the list is empty and the files can still change.
#[cfg(test)]
const RELEASED: &[(i64, &str)] = &[];

/// Its name in the data folder.
pub const FILE: &str = "rusterisk.db";

/// What SQLite calls it when another program holds the file.
const SQLITE_BUSY: u32 = 5;

/// How a change begins. It has the file to itself from the start, so it never waits for another
/// program later on, when it has our only connection and nobody can say how long that takes.
const BEGIN: &str = "BEGIN EXCLUSIVE";

/// The same while another program is known to hold the file. Nobody can look anything up while a
/// change waits, so each one tries only for a moment. The one that gets in has the normal time
/// again, which is the one in `options`.
const BEGIN_BRIEFLY: &str =
    "PRAGMA busy_timeout = 100; BEGIN EXCLUSIVE; PRAGMA busy_timeout = 5000";

/// Keeps one extension from ringing without end.
const MAX_DEVICES_PER_EXTENSION: usize = ::types::limits::DEVICES_PER_EXTENSION;

#[derive(Debug, Error)]
pub enum DbError {
    #[error("not found")]
    NotFound,
    #[error("already exists")]
    AlreadyExists,
    /// Something else has this name or this number.
    #[error("already taken: {0:?}")]
    Taken(Taken),
    /// There is no extension with the number at this place, counted from 0.
    #[error("member {0} of the group does not exist")]
    NoSuchMember(u32),
    #[error("what a call goes to does not exist")]
    NoSuchTarget,
    #[error("a line cannot be like this: {0:?}")]
    Line(LineError),
    #[error("an office cannot be like this: {0:?}")]
    Office(OfficeError),
    #[error("hours cannot be like this: {0:?}")]
    Hours(HoursError),
    /// It cannot go before something else is changed.
    #[error("still in use: {0:?}")]
    InUse(Uses),
    /// Nobody has said that this is meant.
    #[error("the last route to emergency services would go: {offices:?}")]
    LastRoute {
        why: WhyNoRoute,
        offices: Vec<NoRoute>,
    },
    #[error("the extension has as many devices as it can have")]
    TooManyDevices,
    #[error("there are as many addresses of pages as there can be")]
    TooManyOrigins,
    #[error("there are as many connections of other systems as there can be")]
    TooManyConnections,
    /// Nobody has said that the person of this extension calls with a page in a browser.
    #[error("the extension has no page in a browser")]
    NoBrowser,
    /// A connection can only make extensions with the numbers that it was given.
    #[error("the number is none of those that the connection can give out")]
    NotInRange,
    #[error("this is the last account that can sign in")]
    LastAccount,
    /// Whoever asked for this was let in, but no longer would be.
    #[error("the session or the admin token has ended")]
    NotLetIn,
    /// The engine would have to refuse something because of this change.
    #[error("{}: {}", .0.row, .0.rule)]
    BreaksRule(Broken),
    /// The key from a mail is unknown, or was ended.
    #[error("the link is not valid")]
    InvalidLink,
    #[error("the link has expired")]
    LinkExpired,
    #[error("cannot create the database file: {0}")]
    Create(#[from] io::Error),
    #[error("cannot prepare the database: {0}")]
    Migrate(#[from] MigrateError),
    #[error("a newer release has changed the data, and this one does not know how")]
    FromNewerRelease,
    #[error("the table {0} refers to rows that do not exist. Restore the database from a backup")]
    BrokenReferences(String),
    /// SQLite has waited for it, for as long as `options` or `BEGIN_BRIEFLY` says.
    #[error(
        "another program holds the database file {}, so it cannot be read or changed. Look for a \
         copy that is being made of it, and for a tool that has it open",
        FILE
    )]
    Held,
    #[error("database: {0}")]
    Sql(sqlx::Error),
    /// Someone changed the database by hand, or an update changed a rule.
    #[error("the database holds an invalid {0}")]
    Corrupt(&'static str),
    #[error("the engine names a site with a number that no later one can follow")]
    LastRevision,
}

impl From<sqlx::Error> for DbError {
    fn from(error: sqlx::Error) -> Self {
        let code = error.as_database_error().and_then(|error| error.code());
        // The other bits say more about where it happened.
        let kind = code
            .and_then(|code| code.parse::<u32>().ok())
            .map(|code| code & 0xff);
        if kind == Some(SQLITE_BUSY) {
            Self::Held
        } else {
            Self::Sql(error)
        }
    }
}

#[derive(Debug, Clone)]
pub struct DbTiming {
    /// How often to look whether our connection comes back.
    pub look_every: Duration,
    /// After so long, a change does not come to its end any more.
    pub stuck_for: Duration,
}

impl Default for DbTiming {
    fn default() -> Self {
        Self {
            look_every: Duration::from_secs(10),
            stuck_for: Duration::from_secs(60),
        }
    }
}

pub struct NewDevice<'a> {
    pub username: &'a DeviceId,
    pub digest: &'a SipDigest,
}

pub struct NewMobile<'a> {
    pub device: NewDevice<'a>,
    pub name: &'a DeviceName,
    pub platform: Platform,
    pub token_hash: &'a SecretHash,
    /// Always made together with the password.
    pub connection_key: KeyHash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extension {
    pub id: ExtensionId,
    pub number: ExtensionNumber,
    pub name: DisplayName,
    pub devices: Vec<Device>,
    pub takes_messages: bool,
    /// Those that nobody has heard.
    pub new_messages: u32,
    /// There is hardly any room left for new messages.
    pub nearly_full: bool,
    /// How long the phones ring.
    pub seconds: RingSeconds,
    /// Where a call goes that nobody has taken by then. `None`: it ends.
    pub then: Option<Then>,
    /// What people outside see. `None`: the main number of the line.
    pub shows: Option<FullNumber>,
    /// For calls to the outside. `None`: as many as everybody has. 0: nobody outside but emergency
    /// services.
    pub minutes_a_day: Option<u32>,
    /// The connection of another system whose extension this is. `None`: it belongs to the
    /// administrators alone.
    pub owner: Option<ConnectionId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub username: DeviceId,
    pub kind: DeviceKind,
    pub name: Option<DeviceName>,
    pub platform: Option<Platform>,
    /// A page in a browser has none, and every phone has one.
    pub digest: Option<SipDigest>,
    /// Every app has one. `None` if what is stored is not valid.
    pub connection_key: Option<KeyHash>,
    /// The provider whose pushes can wake it, if it has sent a token.
    pub woken_by: Option<&'static str>,
    /// Where a desk phone stands, if somebody has said it.
    pub office: Option<OfficeId>,
    pub created_at: SystemTime,
}

/// What is stored, as far as it is valid. One bad row must not keep the rest from the engine: the
/// next change may be the removal of a stolen phone.
#[derive(Debug, Default)]
pub struct Stored {
    pub offices: Vec<Office>,
    pub extensions: Vec<Extension>,
    pub groups: Vec<Group>,
    pub hours: Vec<Hours>,
    /// Calls to the outside try them in this order.
    pub lines: Vec<Line>,
    pub numbers: Vec<Number>,
    pub limits: Option<Limits>,
    /// Where the pages are from that can be phones.
    pub origins: Vec<PageAddress>,
    /// Whether there are any phones at all, valid or not.
    pub has_phones: bool,
    pub route_removed: RouteRemoved,
    /// What was left out or replaced.
    pub problems: Vec<Broken>,
    /// What is not valid and cannot be left out, so that the engine gets nothing.
    pub unusable: Vec<Broken>,
    /// The same for an engine that uses lines. For any other, it makes no difference.
    pub unusable_lines: Vec<Broken>,
}

/// A change to what the engine is told.
struct SiteChange {
    tx: Transaction<'static, Sqlite>,
    /// What was broken before, with IDs. It is no reason to refuse this change, which may repair
    /// it, or remove a stolen phone.
    before: Vec<Broken>,
}

impl SiteChange {
    /// Whether it breaks a rule that nothing broke before.
    async fn check(&mut self) -> Result<(), DbError> {
        let (after, names) = site::broken(read_site(&mut self.tx).await?);
        let new = after.into_iter().find(|row| !self.before.contains(row));
        new.map_or(Ok(()), |new| Err(DbError::BreaksRule(names.name(new))))
    }

    async fn commit(mut self) -> Result<(), DbError> {
        self.check().await?;
        self.tx.commit().await?;
        Ok(())
    }
}

#[derive(Clone)]
pub struct Db {
    pool: SqlitePool,
    /// When somebody got the only connection the last time.
    handed_out: Arc<Mutex<Instant>>,
    /// Whether another program held the file when the last change wanted to begin. Whoever wants to
    /// begin one takes this first.
    is_held: Arc<tokio::sync::Mutex<bool>>,
    keep: Keep,
    rules: Arc<LineRules>,
    /// `None` if the key of this machine cannot be read.
    vault: Option<Arc<Vault>>,
    engine_says: Arc<dyn Fn() -> EngineSays + Send + Sync>,
}

impl Db {
    /// Whether the file is a database that has our tables. Changes nothing.
    pub async fn exists(path: &Path) -> Result<bool, DbError> {
        // Opening an empty file works, and finds no tables.
        if !path.try_exists()? {
            return Ok(false);
        }
        let mut connection = options(path).create_if_missing(false).connect().await?;
        let tables = sqlx::query("SELECT 1 FROM sqlite_schema WHERE name = 'extensions'")
            .fetch_optional(&mut connection)
            .await?;
        connection.close().await?;
        Ok(tables.is_some())
    }

    /// Writes a whole copy to this file, which is there and empty. Nobody can change anything
    /// meanwhile.
    pub async fn copy(from: &Path, to: &Path) -> Result<(), DbError> {
        let to = to.to_str();
        let to = to.ok_or_else(|| io::Error::other("the path to it is not text"))?;
        let mut connection = options(from).create_if_missing(false).connect().await?;
        let copy = sqlx::query("VACUUM INTO ?").bind(to);
        let copied = copy.execute(&mut connection).await;
        connection.close().await?;
        copied?;
        Ok(())
    }

    /// Opens the database, creates it if needed, and brings its tables up to date.
    pub async fn open(path: &Path) -> Result<Self, DbError> {
        Self::open_with(path, &MIGRATIONS).await
    }

    async fn open_with(path: &Path, migrations: &Migrator) -> Result<Self, DbError> {
        // SQLite would create the file readable by everyone, and a restored copy can have any
        // mode. The journal beside it gets the same one.
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)?;
        file.set_permissions(Permissions::from_mode(0o600))?;
        drop(file);
        migrate(path, migrations).await?;
        let handed_out = Arc::new(Mutex::new(Instant::now()));
        let last = handed_out.clone();
        let pool = SqlitePoolOptions::new()
            // Changes take milliseconds, so nothing gains from more, and none has to wait for a
            // lock that another one holds.
            .max_connections(1)
            // It does not get old, and another program can hold the file when a new one is opened.
            .max_lifetime(None)
            .idle_timeout(None)
            // SQLite takes a change back by itself when the disk is full, but sqlx goes on
            // believing that it has begun. Such a connection can never begin another, so a new one
            // takes its place.
            .before_acquire(move |connection, _| {
                *last.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
                let is_free = !connection.is_in_transaction();
                Box::pin(async move { Ok(is_free) })
            })
            .connect_with(options(path).foreign_keys(true))
            .await?;
        Ok(Self {
            pool,
            handed_out,
            is_held: Arc::default(),
            keep: Keep::default(),
            rules: Arc::default(),
            vault: None,
            engine_says: Arc::new(EngineSays::default),
        })
    }

    /// From now on, what lines sign in with can be read.
    pub fn with_vault(self, vault: Option<Arc<Vault>>) -> Self {
        Self { vault, ..self }
    }

    pub fn vault(&self) -> Option<&Vault> {
        self.vault.as_deref()
    }

    /// From now on, lines can be like this. Until then, none can be added.
    pub fn with_line_rules(self, rules: LineRules) -> Self {
        Self {
            rules: Arc::new(rules),
            ..self
        }
    }

    /// From now on, this says what the call engine knows. So a change can say how many calls end with
    /// it, and for how many phones emergency services see another address after it.
    pub fn with_engine(self, says: impl Fn() -> EngineSays + Send + Sync + 'static) -> Self {
        Self {
            engine_says: Arc::new(says),
            ..self
        }
    }

    pub fn line_rules(&self) -> &LineRules {
        &self.rules
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }

    /// Reads all of it, and gives the first thing that is wrong with it.
    pub async fn damage(&self) -> Result<Option<String>, DbError> {
        let row = sqlx::query("PRAGMA integrity_check(1)").fetch_one(&self.pool);
        let found: String = row.await?.try_get(0)?;
        Ok((found != "ok").then_some(found))
    }

    /// Ends when whoever has our only connection has not given it back for a long time, so nobody
    /// else can read or change anything. A new start gives us another one. It would not help
    /// against another program that holds the file, or a full disk.
    pub async fn until_stuck(self, timing: DbTiming) {
        loop {
            // It goes back at once. Nothing is asked of the file, because that could take long, and
            // everybody else would have to wait.
            drop(timeout(timing.stuck_for, self.pool.acquire()).await);
            let handed_out = *self
                .handed_out
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if handed_out.elapsed() >= timing.stuck_for {
                let seconds = timing.stuck_for.as_secs();
                error!(
                    seconds,
                    "a change to the database does not come to its end, and nothing else can begin"
                );
                return;
            }
            sleep(timing.look_every).await;
        }
    }

    /// Starts a change. It takes its place in the queue of writers at once: SQLite does not wait
    /// when something that has already been reading wants to write, but fails.
    ///
    /// On a task of its own, which comes to its end even if nobody waits for it any more. A change
    /// that has begun is always either finished or taken back, so that the next one can begin.
    async fn begin(&self) -> Result<Transaction<'static, Sqlite>, DbError> {
        let (pool, is_held) = (self.pool.clone(), self.is_held.clone());
        let begun = tokio::spawn(async move {
            let mut is_held = is_held.lock().await;
            let begin = if *is_held { BEGIN_BRIEFLY } else { BEGIN };
            let begun = pool.begin_with(begin).await.map_err(DbError::from);
            *is_held = matches!(begun, Err(DbError::Held));
            begun
        });
        // The task ends without a result only if sqlx panics.
        begun.await.map_err(|_| sqlx::Error::WorkerCrashed)?
    }

    /// Starts a change that someone asked for. What let them in was checked before their request
    /// had arrived completely, which can take half a minute. It is checked again here, where
    /// nothing can happen in between.
    async fn begin_for(&self, by: &Caller) -> Result<Transaction<'static, Sqlite>, DbError> {
        let mut tx = self.begin().await?;
        let still_in = match (&by.who, &by.session) {
            (Who::Account(_), Some(session)) => {
                let session = session.to_hex();
                accounts::live_session(&mut *tx, &session).await?.is_some()
            }
            (Who::Account(_), None) => false,
            (Who::AdminToken, _) => !accounts::any_account(&mut *tx).await?,
            (Who::Connection(asking), _) => {
                connections::still_works(&mut tx, asking, SystemTime::now()).await?
            }
            // The change itself finds nothing when their phone, code or link is gone.
            (Who::Device(_) | Who::PairingCode | Who::MailLink | Who::Unknown, _) => true,
        };
        if still_in {
            Ok(tx)
        } else {
            Err(DbError::NotLetIn)
        }
    }

    async fn begin_site_change(&self, by: &Caller) -> Result<SiteChange, DbError> {
        let mut tx = self.begin_for(by).await?;
        let (before, _) = site::broken(read_site(&mut tx).await?);
        Ok(SiteChange { tx, before })
    }

    /// What the engine is told, all from one moment. The extensions are in the order of their
    /// numbers, each with its desk phones first and its page in a browser last.
    pub async fn stored(&self) -> Result<Stored, DbError> {
        let mut tx = self.pool.begin().await?;
        let stored = read_site(&mut tx).await?;
        tx.commit().await?;
        Ok(stored)
    }

    pub async fn rename_extension(
        &self,
        by: &Caller,
        number: &ExtensionNumber,
        name: &DisplayName,
    ) -> Result<(), DbError> {
        let mut change = self.begin_site_change(by).await?;
        let tx = &mut change.tx;
        let result = sqlx::query("UPDATE extensions SET name = ? WHERE number = ?")
            .bind(name.as_str())
            .bind(number.as_str())
            .execute(&mut **tx)
            .await?;
        found(result.rows_affected())?;
        let action = Action::RenameExtension;
        self.record(tx, by, action, number.as_str(), None).await?;
        change.commit().await
    }

    pub async fn delete_extension(
        &self,
        by: &Caller,
        number: &ExtensionNumber,
    ) -> Result<(), DbError> {
        let mut change = self.begin_site_change(by).await?;
        let tx = &mut change.tx;
        nobody_uses_extension(tx, number).await?;
        voicemail::erase_mailbox_of(tx, number).await?;
        let result = sqlx::query("DELETE FROM extensions WHERE number = ?")
            .bind(number.as_str())
            .execute(&mut **tx)
            .await?;
        found(result.rows_affected())?;
        let action = Action::DeleteExtension;
        self.record(tx, by, action, number.as_str(), None).await?;
        change.commit().await
    }

    /// Takes back a pairing code that no phone has used yet.
    pub async fn cancel_pairing_code(
        &self,
        by: &Caller,
        number: &ExtensionNumber,
        code: &SecretHash,
    ) -> Result<(), DbError> {
        let mut tx = self.begin_for(by).await?;
        let result = sqlx::query(
            "DELETE FROM pairing_codes WHERE code_hash = ? \
             AND extension_id = (SELECT id FROM extensions WHERE number = ?)",
        )
        .bind(code.to_hex())
        .bind(number.as_str())
        .execute(&mut *tx)
        .await?;
        found(result.rows_affected())?;
        self.record(&mut tx, by, Action::CancelPairing, number.as_str(), None)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Whoever was pairing a phone makes a new code after a start of the server.
    pub async fn forget_pairing_codes(&self) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        sqlx::query("DELETE FROM pairing_codes")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Uses up a pairing code and adds the phone that presented it, or does neither.
    pub async fn pair(
        &self,
        by: &Caller,
        code: &SecretHash,
        mobile: NewMobile<'_>,
    ) -> Result<(ExtensionNumber, DisplayName), DbError> {
        // Anyone can ask for this, and only one change can go on at a time. So a code has to be
        // good before it holds up anybody.
        extension_to_pair(&mut *self.pool.acquire().await?, code).await?;
        let mut change = self.begin_site_change(by).await?;
        let tx = &mut change.tx;
        let id = extension_to_pair(tx, code).await?;
        let id = id.as_str();
        sqlx::query("DELETE FROM pairing_codes WHERE code_hash = ?")
            .bind(code.to_hex())
            .execute(&mut **tx)
            .await?;
        let extension = sqlx::query("SELECT number, name FROM extensions WHERE id = ?")
            .bind(id)
            .fetch_one(&mut **tx)
            .await?;
        let number = ExtensionNumber::parse(extension.try_get("number")?)
            .map_err(|_| DbError::Corrupt("extension number"))?;
        let name = DisplayName::parse(extension.try_get("name")?)
            .map_err(|_| DbError::Corrupt("extension name"))?;
        add_device(tx, id, &mobile.device, Some(&mobile)).await?;
        let device = Some(mobile.device.username);
        self.record(tx, by, Action::Pair, number.as_str(), device)
            .await?;
        change.commit().await?;
        Ok((number, name))
    }

    pub async fn device_with_token(&self, token: &SecretHash) -> Result<Option<DeviceId>, DbError> {
        sqlx::query("SELECT username FROM devices WHERE token_hash = ?")
            .bind(token.to_hex())
            .fetch_optional(&self.pool)
            .await?
            .map(|row| {
                DeviceId::parse(row.try_get("username")?)
                    .map_err(|_| DbError::Corrupt("device username"))
            })
            .transpose()
    }

    pub async fn delete_device(&self, by: &Caller, username: &DeviceId) -> Result<(), DbError> {
        let mut change = self.begin_site_change(by).await?;
        let tx = &mut change.tx;
        let row = sqlx::query(
            "SELECT number FROM extensions WHERE id IN \
             (SELECT extension_id FROM devices WHERE username = ?1 \
              UNION ALL SELECT extension_id FROM browsers WHERE username = ?1)",
        )
        .bind(username.as_str())
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(DbError::NotFound)?;
        // A page in a browser is one of the phones, and goes the same way.
        for sql in [
            "DELETE FROM devices WHERE username = ?",
            "DELETE FROM browsers WHERE username = ?",
        ] {
            sqlx::query(sql)
                .bind(username.as_str())
                .execute(&mut **tx)
                .await?;
        }
        // Whatever is stored there must not keep the phone from being removed.
        let number = String::from_utf8_lossy(row.try_get("number")?);
        self.record(tx, by, Action::DeleteDevice, &number, Some(username))
            .await?;
        change.commit().await
    }
}

fn options(path: &Path) -> SqliteConnectOptions {
    SqliteConnectOptions::new()
        .filename(path)
        // Everything is in the one file between changes, so a copy of it is a backup.
        .journal_mode(SqliteJournalMode::Truncate)
        // Passwords are shown once, so an answered request must survive a power cut.
        .synchronous(SqliteSynchronous::Full)
        // For someone looking at the file with another program.
        .busy_timeout(Duration::from_secs(5))
        // The container has nowhere to write temporary files.
        .pragma("temp_store", "memory")
        .disable_statement_logging()
}

/// Rebuilding a table means deleting the old one. With foreign keys on, that would delete every
/// row that refers to it, and they cannot be turned off once a migration has begun.
async fn migrate(path: &Path, migrations: &Migrator) -> Result<(), DbError> {
    let mut connection = options(path).foreign_keys(false).connect().await?;
    let up_to_date = migrations.run(&mut connection).await;
    up_to_date.map_err(|error| match error {
        MigrateError::VersionMissing(_) => DbError::FromNewerRelease,
        error => error.into(),
    })?;
    let broken = sqlx::query("PRAGMA foreign_key_check")
        .fetch_optional(&mut connection)
        .await?;
    if let Some(row) = broken {
        return Err(DbError::BrokenReferences(row.try_get("table")?));
    }
    connection.close().await?;
    Ok(())
}

/// The ID of the extension that this pairing code is for, as long as it is good. It ends with what
/// let in the person who made it.
async fn extension_to_pair(
    connection: &mut SqliteConnection,
    code: &SecretHash,
) -> Result<String, DbError> {
    let row = sqlx::query(
        "SELECT extension_id, session FROM pairing_codes WHERE code_hash = ? AND expires_at > ?",
    )
    .bind(code.to_hex())
    .bind(unix_seconds(SystemTime::now()))
    .fetch_optional(&mut *connection)
    .await?
    .ok_or(DbError::NotFound)?;
    let still_in = match row.try_get("session")? {
        Some(session) => accounts::live_session(connection, session).await?.is_some(),
        None => !accounts::any_account(connection).await?,
    };
    if !still_in {
        return Err(DbError::NotFound);
    }
    Ok(row.try_get("extension_id")?)
}

/// Give this a transaction, so that all of it is from one moment.
async fn read_site(connection: &mut SqliteConnection) -> Result<Stored, DbError> {
    let mut stored = Stored::default();
    stored.offices = read_offices(connection, &mut stored.unusable).await?;
    let rows = sqlx::query(
        "SELECT e.id, e.number, e.name AS display_name, e.voicemail, e.seconds, \
                e.then_extension, e.then_group, e.shows, e.minutes_a_day, e.connection, \
                (SELECT count(*) FROM voicemail v WHERE v.extension_id = e.id \
                 AND v.heard = 0 AND v.wanted IS NULL) AS new_messages, \
                d.username, d.kind, d.name AS device_name, d.platform, d.digest, d.created_at, \
                d.connection_key, d.push_provider, d.push_token, d.push_environment, d.office \
         FROM extensions e LEFT JOIN devices d ON d.extension_id = e.id \
         ORDER BY length(e.number), e.number, d.kind, d.created_at, d.username",
    )
    .fetch_all(&mut *connection)
    .await?;

    let mut current: Option<(&[u8], Option<Extension>)> = None;
    for row in &rows {
        // Compared as they are, so that two bad ones are not taken for the same.
        let id: &[u8] = row.try_get("id")?;
        if current.as_ref().is_none_or(|(last, _)| *last != id) {
            stored
                .extensions
                .extend(current.take().and_then(|(_, e)| e));
            let extension = extension_from(row, id, &mut stored.problems)?;
            current = Some((id, extension));
        }
        stored.has_phones |= text(row, "username")?.is_some();
        if let Some((_, Some(extension))) = &mut current {
            extension
                .devices
                .extend(device_from(row, &mut stored.problems)?);
        }
    }
    stored.extensions.extend(current.and_then(|(_, e)| e));
    read_browsers(connection, &mut stored).await?;
    stored.origins = read_origins(connection, &mut stored.problems).await?;
    stored.groups = read_groups(connection, &mut stored.problems).await?;
    stored.hours = read_hours(connection, &mut stored.problems).await?;
    stored.lines = read_lines(connection, &mut stored.unusable_lines).await?;
    stored.numbers = read_numbers(connection, &mut stored.problems).await?;
    stored.limits = read_limits(connection, &mut stored.problems).await?;
    let row = sqlx::query("SELECT route_removed FROM site").fetch_one(connection);
    stored.route_removed = RouteRemoved::from_stored(row.await?.try_get(0)?);
    Ok(stored)
}

/// Whether this extension can have one more phone. Its page in a browser counts as one.
async fn has_room(connection: &mut SqliteConnection, extension_id: &str) -> Result<(), DbError> {
    let row = sqlx::query(
        "SELECT (SELECT count(*) FROM devices WHERE extension_id = ?1) \
              + (SELECT count(*) FROM browsers WHERE extension_id = ?1) AS devices",
    )
    .bind(extension_id)
    .fetch_one(connection)
    .await?;
    let devices = usize::try_from(row.try_get::<i64, _>("devices")?).unwrap_or(usize::MAX);
    if devices >= MAX_DEVICES_PER_EXTENSION {
        return Err(DbError::TooManyDevices);
    }
    Ok(())
}

/// Adds a desk phone, or a mobile phone when its details are given.
async fn add_device(
    connection: &mut SqliteConnection,
    extension_id: &str,
    device: &NewDevice<'_>,
    mobile: Option<&NewMobile<'_>>,
) -> Result<(), DbError> {
    has_room(connection, extension_id).await?;
    let kind = if mobile.is_some() {
        DeviceKind::App
    } else {
        DeviceKind::Desk
    };
    sqlx::query(
        "INSERT INTO devices \
         (username, extension_id, kind, name, platform, digest, token_hash, connection_key, \
          created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(device.username.as_str())
    .bind(extension_id)
    .bind(kind_name(kind))
    .bind(mobile.map(|m| m.name.as_str()))
    .bind(mobile.map(|m| m.platform.as_str()))
    .bind(device.digest.expose())
    .bind(mobile.map(|m| m.token_hash.to_hex()))
    .bind(mobile.map(|m| m.connection_key.to_hex()))
    .bind(unix_seconds(SystemTime::now()))
    .execute(connection)
    .await?;
    Ok(())
}

/// Text from a row. SQLite does not check that it is valid UTF-8, and one bad row must
/// not stop the rest, so bad text becomes text that no rule allows.
fn text<'r>(row: &'r SqliteRow, column: &str) -> Result<Option<&'r str>, DbError> {
    let bytes: Option<&[u8]> = row.try_get(column)?;
    Ok(bytes.map(|bytes| std::str::from_utf8(bytes).unwrap_or("\0")))
}

/// Something about a row that whoever looks after the phones should know.
fn problem(row: String, rule: &str) -> Broken {
    Broken {
        row: row.into(),
        rule: rule.into(),
    }
}

/// `None` when the engine cannot be given this extension.
fn extension_from(
    row: &SqliteRow,
    id: &[u8],
    problems: &mut Vec<Broken>,
) -> Result<Option<Extension>, DbError> {
    let Ok(number) = ExtensionNumber::parse(text(row, "number")?.unwrap_or_default()) else {
        let row = format!("extension {:?}", String::from_utf8_lossy(id));
        problems.push(problem(row, "Left out: its number is not valid."));
        return Ok(None);
    };
    let Some(id) = extension_id_from(row, "id")? else {
        let row = format!("extension {number}");
        problems.push(problem(row, "Left out: its ID is not valid."));
        return Ok(None);
    };
    let name = match DisplayName::parse(text(row, "display_name")?.unwrap_or_default()) {
        Ok(name) => name,
        // Better that callers see a number than that nobody can call.
        Err(_) => {
            let row = format!("extension {number}");
            problems.push(problem(row, "Shows its number: its name is not valid."));
            DisplayName::from(&number)
        }
    };
    let new_messages: i64 = row.try_get("new_messages")?;
    let whose = || format!("extension {number}");
    let shows = text(row, "shows")?.and_then(|shown| {
        let shown = FullNumber::parse(shown);
        let row = || format!("{SHOWN_BY}{number}");
        shown
            .inspect_err(|_| problems.push(problem(row(), "Left out: it is not a number.")))
            .ok()
    });
    let minutes: Option<i64> = row.try_get("minutes_a_day")?;
    let minutes_a_day = minutes.map(|minutes| {
        u32::try_from(minutes).unwrap_or_else(|_| {
            let row = format!("{MINUTES_OF}{number}");
            problems.push(problem(row, "Calls nobody outside: they are not valid."));
            0
        })
    });
    let owner: Option<i64> = row.try_get("connection")?;
    Ok(Some(Extension {
        id,
        owner: owner
            .and_then(|id| u32::try_from(id).ok())
            .map(ConnectionId),
        seconds: seconds_from(row, whose, problems)?,
        then: then_from(row, whose, problems)?,
        shows,
        minutes_a_day,
        number,
        name,
        devices: Vec::new(),
        takes_messages: row.try_get("voicemail")?,
        new_messages: u32::try_from(new_messages).unwrap_or_default(),
        nearly_full: new_messages >= NEARLY_FULL,
    }))
}

/// `None` when what is stored is no ID.
fn extension_id_from(row: &SqliteRow, column: &str) -> Result<Option<ExtensionId>, DbError> {
    Ok(text(row, column)?.and_then(|id| ExtensionId::parse(id).ok()))
}

/// `None` when the engine cannot be given this device, or the row is an extension without devices.
fn device_from(row: &SqliteRow, problems: &mut Vec<Broken>) -> Result<Option<Device>, DbError> {
    let Some(stored_username) = text(row, "username")? else {
        return Ok(None);
    };
    let mut problem =
        |rule| problems.push(problem(format!("device {}", shown(stored_username)), rule));
    let Ok(username) = DeviceId::parse(stored_username) else {
        problem("Left out: its username is not valid.");
        return Ok(None);
    };
    let Ok(digest) = SipDigest::parse(text(row, "digest")?.unwrap_or_default()) else {
        problem("Left out: the digest of its password is not valid.");
        return Ok(None);
    };
    let digest = Some(digest);
    let Some(kind) = kind_named(text(row, "kind")?.unwrap_or_default()) else {
        problem("Left out: it is no kind of phone.");
        return Ok(None);
    };
    let connection_key = text(row, "connection_key")?.and_then(|key| KeyHash::parse(key).ok());
    // The engine is not told these two.
    let name = text(row, "device_name")?.and_then(|name| {
        let parsed = DeviceName::parse(name);
        parsed
            .inspect_err(|_| problem("Shown without its name, which is not valid."))
            .ok()
    });
    let platform = text(row, "platform")?;
    let woken_by = match text(row, "push_token")? {
        None => None,
        Some(token) => {
            let provider = text(row, "push_provider")?.unwrap_or_default();
            let environment = text(row, "push_environment")?.unwrap_or_default();
            let target = PushTarget::parse(provider, token, environment);
            let target = target.inspect_err(|_| problem("Not woken: its token is not valid."));
            target.ok().map(|target| target.provider())
        }
    };
    let office: Option<i64> = row.try_get("office")?;
    Ok(Some(Device {
        username,
        kind,
        name,
        platform: platform.and_then(|platform| Platform::parse(platform).ok()),
        digest,
        connection_key,
        woken_by,
        // The table has only those that there are.
        office: office.and_then(|id| u32::try_from(id).ok()).map(OfficeId),
        created_at: from_unix_seconds(row.try_get("created_at")?),
    }))
}

/// A name that may be anything, in one line and not too long.
fn shown(name: &str) -> String {
    if DeviceId::parse(name).is_ok() {
        name.to_owned()
    } else {
        format!("{:?}", name.chars().take(40).collect::<String>())
    }
}

fn already_exists(error: sqlx::Error) -> DbError {
    match &error {
        sqlx::Error::Database(inner) if inner.is_unique_violation() => DbError::AlreadyExists,
        _ => error.into(),
    }
}

fn found(rows: u64) -> Result<(), DbError> {
    if rows == 0 {
        Err(DbError::NotFound)
    } else {
        Ok(())
    }
}

pub(crate) fn unix_seconds(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_secs()).ok())
        .unwrap_or(0)
}

pub(crate) fn from_unix_seconds(seconds: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(u64::try_from(seconds).unwrap_or(0))
}

/// Lines for the tests of others.
#[cfg(test)]
pub use lines::tests as test_lines;

#[cfg(test)]
impl Db {
    /// Something begins a change, and never ends it.
    pub async fn forget_a_change(&self) {
        std::mem::forget(self.begin().await.unwrap());
    }
}

#[cfg(test)]
mod tests {
    use std::{future::poll_fn, pin::pin, task::Poll};

    use tempfile::TempDir;

    use super::*;
    use crate::{
        push::Reach,
        site::{Facts, describe},
        types::{ConnectionKey, DatabaseId, DeviceToken, PairingCode, new_device_id, new_password},
    };

    struct Credentials {
        username: DeviceId,
        digest: SipDigest,
    }

    impl Credentials {
        fn new() -> Self {
            let username = new_device_id();
            let digest = SipDigest::new(&username, &new_password());
            Self { username, digest }
        }

        fn device(&self) -> NewDevice<'_> {
            NewDevice {
                username: &self.username,
                digest: &self.digest,
            }
        }
    }

    pub(super) async fn open() -> (TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("test.db")).await.unwrap();
        (dir, db)
    }

    /// Whoever asked for it goes away in the middle, such as someone who closes the browser.
    async fn cut_off(work: impl Future, after_polls: u32) {
        let mut work = pin!(work);
        let mut polls = 0;
        poll_fn(|context| {
            polls += 1;
            if polls > after_polls {
                return Poll::Ready(());
            }
            work.as_mut().poll(context).map(|_| ())
        })
        .await;
    }

    #[tokio::test]
    async fn what_was_cut_off_holds_up_no_later_change() {
        let (dir, db) = open().await;
        let file = dir.path().join("test.db");
        let mut other = options(&file).connect().await.unwrap();
        for polls in 0..20 {
            cut_off(db.begin(), polls).await;
            // Such as `reset-account`, while this program does nothing else.
            let begun = sqlx::raw_sql("BEGIN IMMEDIATE; ROLLBACK").execute(&mut other);
            begun.await.unwrap();
            cut_off(db.begin(), polls).await;
            let next = timeout(Duration::from_secs(10), db.begin()).await;
            next.expect("in time").unwrap().commit().await.unwrap();

            let number = (200 + polls).to_string();
            cut_off(add(&db, &number), polls).await;
            cut_off(db.stored(), polls).await;
            let next = (300 + polls).to_string();
            let next = timeout(Duration::from_secs(10), add(&db, &next)).await;
            next.expect("in time").unwrap();
        }
    }

    const IMPATIENT: DbTiming = DbTiming {
        look_every: Duration::from_millis(10),
        stuck_for: Duration::from_millis(300),
    };

    #[tokio::test]
    async fn a_change_that_nobody_ends_is_noticed() {
        let (_dir, db) = open().await;
        let watch = async || {
            let wait = Duration::from_secs(2);
            timeout(wait, db.clone().until_stuck(IMPATIENT)).await
        };
        assert!(watch().await.is_err(), "all is well");
        db.forget_a_change().await;
        watch().await.unwrap();
    }

    /// Pushes and pages need to read only.
    #[tokio::test]
    async fn looking_after_the_connection_holds_up_nobody() {
        let (dir, db) = open().await;
        let file = dir.path().join("test.db");
        let mut other = options(&file).connect().await.unwrap();
        let begun = sqlx::raw_sql("BEGIN IMMEDIATE").execute(&mut other);
        begun.await.unwrap();
        let watch = tokio::spawn(db.clone().until_stuck(IMPATIENT));
        for _ in 0..20 {
            sleep(IMPATIENT.look_every).await;
            let read = timeout(Duration::from_secs(1), db.stored()).await;
            read.expect("nobody holds it up").unwrap();
        }
        assert!(!watch.is_finished());
        watch.abort();
    }

    /// It does not end the service either, which would not make any room.
    #[tokio::test]
    async fn after_a_full_disk_everything_works_again() {
        let (_dir, db) = open().await;
        sqlx::query("PRAGMA max_page_count = 1")
            .execute(&db.pool)
            .await
            .unwrap();
        let mut full = Ok(());
        for number in 200..999 {
            full = add(&db, &number.to_string()).await.map(|_| ());
            if full.is_err() {
                break;
            }
        }
        let error = full.unwrap_err();
        assert!(error.to_string().contains("full"), "{error}");
        // Only the connection from before has no room.
        add(&db, "101").await.unwrap();
    }

    /// Whoever only guesses gets no nearer to the place of the one that is changing something.
    #[tokio::test]
    async fn strangers_wait_for_no_change() {
        let (dir, db) = open().await;
        let file = dir.path().join("test.db");
        let mut other = options(&file).connect().await.unwrap();
        let begun = sqlx::raw_sql("BEGIN IMMEDIATE").execute(&mut other);
        begun.await.unwrap();
        let (key, phone) = (SecretHash::of("a guess"), Credentials::new());
        let phone = NewMobile {
            device: phone.device(),
            name: &DeviceName::parse("Phone").unwrap(),
            platform: Platform::Ios,
            token_hash: &key,
            connection_key: ConnectionKey::generate().hash(),
        };
        let paired = db.pair(&Caller::admin(), &key, phone).await;
        assert!(matches!(paired, Err(DbError::NotFound)), "{paired:?}");
        let confirmed = db.confirm_mail(&Caller::admin(), &key).await;
        assert!(
            matches!(confirmed, Err(DbError::InvalidLink)),
            "{confirmed:?}"
        );
        // Another one does wait, and hears that it was in vain.
        let error = add(&db, "101").await.unwrap_err();
        assert!(matches!(error, DbError::Held), "{error}");
        assert!(error.to_string().contains(FILE), "{error}");
    }

    /// While a change waits, nobody can look anything up.
    #[tokio::test]
    async fn only_the_first_change_waits_long_for_another_program() {
        let (dir, db) = open().await;
        let file = dir.path().join("test.db");
        let mut other = options(&file).connect().await.unwrap();
        let mut sql = async |statement| {
            let done = sqlx::raw_sql(statement).execute(&mut other);
            done.await.unwrap();
        };
        sql("BEGIN IMMEDIATE").await;
        assert!(matches!(add(&db, "101").await, Err(DbError::Held)));
        let start = Instant::now();
        for _ in 0..5 {
            assert!(matches!(add(&db, "101").await, Err(DbError::Held)));
        }
        assert!(start.elapsed() < Duration::from_secs(4));
        sql("ROLLBACK").await;
        add(&db, "101").await.unwrap();
        // From then on, each has the normal time again.
        sql("BEGIN IMMEDIATE").await;
        let release = async {
            sleep(Duration::from_secs(1)).await;
            sql("ROLLBACK").await;
        };
        let (added, ()) = tokio::join!(add(&db, "102"), release);
        added.unwrap();
    }

    pub(super) async fn add(db: &Db, number: &str) -> Result<DeviceId, DbError> {
        let desk = Credentials::new();
        let number = ExtensionNumber::parse(number).unwrap();
        let name = DisplayName::parse("Reception").unwrap();
        db.create_extension(&Caller::admin(), &number, &name, desk.device())
            .await?;
        Ok(desk.username)
    }

    pub(super) async fn new_code(db: &Db, number: &str, life: Duration) -> SecretHash {
        let code = SecretHash::of(PairingCode::generate().expose());
        let number = ExtensionNumber::parse(number).unwrap();
        db.create_pairing_code(&Caller::admin(), &number, &code, SystemTime::now() + life)
            .await
            .unwrap();
        code
    }

    pub(super) async fn pair(
        db: &Db,
        code: &SecretHash,
    ) -> Result<(DeviceId, SecretHash), DbError> {
        let phone = Credentials::new();
        let token_hash = SecretHash::of(DeviceToken::generate().expose());
        db.pair(
            &Caller::admin(),
            code,
            NewMobile {
                device: phone.device(),
                name: &DeviceName::parse("Phone").unwrap(),
                platform: Platform::Ios,
                token_hash: &token_hash,
                connection_key: ConnectionKey::generate().hash(),
            },
        )
        .await?;
        Ok((phone.username, token_hash))
    }

    const MINUTE: Duration = Duration::from_secs(60);

    #[tokio::test]
    async fn settings_are_on() {
        let (_dir, db) = open().await;
        for (pragma, expected) in [
            ("foreign_keys", 1),
            // FULL. Less than that can lose an answered request in a power cut.
            ("synchronous", 2),
            // MEMORY.
            ("temp_store", 2),
        ] {
            let sql = format!("PRAGMA {pragma}");
            let row = sqlx::query(&sql).fetch_one(&db.pool).await.unwrap();
            assert_eq!(row.get::<i64, _>(0), expected, "{pragma}");
        }
        let row = sqlx::query("PRAGMA journal_mode");
        let row = row.fetch_one(&db.pool).await.unwrap();
        assert_eq!(row.get::<&str, _>(0), "truncate");
    }

    #[tokio::test]
    async fn files_are_private_even_after_a_careless_restore() {
        let (dir, db) = open().await;
        add(&db, "101").await.unwrap();
        db.close().await;
        let path = dir.path().join("test.db");
        std::fs::set_permissions(&path, Permissions::from_mode(0o644)).unwrap();
        let db = Db::open(&path).await.unwrap();
        // The journal is there while a change is being made.
        add(&db, "102").await.unwrap();
        for entry in std::fs::read_dir(dir.path()).unwrap() {
            let entry = entry.unwrap();
            let mode = entry.metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{:?}", entry.file_name());
        }
    }

    #[tokio::test]
    async fn a_copy_of_the_file_is_a_backup() {
        let (dir, db) = open().await;
        add(&db, "101").await.unwrap();
        let copy = dir.path().join("copy.db");
        std::fs::copy(dir.path().join("test.db"), &copy).unwrap();
        let copy = Db::open(&copy).await.unwrap();
        assert_eq!(
            copy.stored().await.unwrap().extensions,
            db.stored().await.unwrap().extensions
        );
    }

    #[tokio::test]
    async fn a_database_without_tables_does_not_exist_yet() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        assert!(!Db::exists(&path).await.unwrap());
        assert!(!path.exists(), "looking must not create it");
        std::fs::write(&path, "").unwrap();
        assert!(!Db::exists(&path).await.unwrap());
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        Db::open(&path).await.unwrap().close().await;
        assert!(Db::exists(&path).await.unwrap());
        std::fs::write(&path, "this is something else entirely").unwrap();
        assert!(Db::exists(&path).await.is_err());
    }

    /// The shipped migrations and one more, as a later release would have.
    async fn with_migration(sql: &str) -> (TempDir, Migrator) {
        let dir = tempfile::tempdir().unwrap();
        for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/migrations")).unwrap()
        {
            let entry = entry.unwrap();
            std::fs::copy(entry.path(), dir.path().join(entry.file_name())).unwrap();
        }
        std::fs::write(dir.path().join("9999_later.sql"), sql).unwrap();
        let migrations = Migrator::new(dir.path()).await.unwrap();
        (dir, migrations)
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// A database that has run a file refuses a server whose file has changed, so a change to a
    /// file that is out would end every update.
    #[test]
    fn what_a_release_has_carried_stays_as_it_was() {
        let now: Vec<(i64, String)> = MIGRATIONS
            .iter()
            .map(|m| (m.version, hex(&m.checksum)))
            .collect();
        for (version, checksum) in RELEASED {
            let found = now.iter().find(|(number, _)| number == version);
            let found = found.unwrap_or_else(|| panic!("migration {version} is gone"));
            assert_eq!(
                &found.1, checksum,
                "migration {version} has changed since its release"
            );
        }
        // The list is in the order of the files and leaves none out: a file between two that are
        // out would run on a database that already has the later one.
        let released: Vec<i64> = RELEASED.iter().map(|(version, _)| *version).collect();
        let first: Vec<i64> = now
            .iter()
            .map(|(version, _)| *version)
            .take(released.len())
            .collect();
        assert_eq!(released, first);
    }

    /// The test above has to be able to fail.
    #[test]
    fn a_changed_file_has_another_checksum() {
        let first = MIGRATIONS.iter().next().unwrap();
        let sql = format!("{}\n-- one more line", first.sql);
        let changed = sqlx::migrate::Migration::new(
            first.version,
            first.description.clone(),
            first.migration_type,
            sql.into(),
            first.no_tx,
        );
        assert_eq!(hex(&first.checksum).len(), 96);
        assert_ne!(hex(&first.checksum), hex(&changed.checksum));
    }

    /// Otherwise an update alone would give every engine a new site. The hash is what the release
    /// says of these rows that first led calls which nobody takes to the messages of an extension.
    /// That was before the first office of its own.
    #[tokio::test]
    async fn the_first_database_still_means_the_same_site() {
        let files = tempfile::tempdir().unwrap();
        let first = concat!(env!("CARGO_MANIFEST_DIR"), "/migrations/0001_first.sql");
        std::fs::copy(first, files.path().join("0001_first.sql")).unwrap();
        let first = Migrator::new(files.path()).await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let db = Db::open_with(&path, &first).await.unwrap();
        let rows = format!(
            "INSERT INTO extensions (id, number, name, created_at, voicemail) VALUES \
             ('{one}', '101', 'Reception', 0, 1), ('{two}', '102', 'Workshop', 0, 0); \
             INSERT INTO devices (username, extension_id, kind, digest, created_at) VALUES \
             ('d0000000000000001', '{one}', 'desk', '{a}', 0), \
             ('d0000000000000003', '{two}', 'desk', '{d}', 0); \
             INSERT INTO devices (username, extension_id, kind, platform, digest, connection_key, \
             token_hash, push_provider, push_token, push_environment, created_at) VALUES \
             ('d0000000000000002', '{one}', 'mobile', 'ios', '{b}', '{key}', 't', 'apns', '{key}', \
             'production', 0)",
            one = "1".repeat(32),
            two = "2".repeat(32),
            a = "a".repeat(32),
            b = "b".repeat(32),
            d = "d".repeat(32),
            key = "c".repeat(64),
        );
        sqlx::raw_sql(&rows).execute(&db.pool).await.unwrap();
        db.close().await;

        let db = Db::open(&path).await.unwrap();
        let database = DatabaseId::parse("0123456789abcdef0123456789abcdef").unwrap();
        let facts = Facts {
            zone: "Australia/Brisbane".into(),
            reach: Reach {
                apns: true,
                fcm: false,
            },
            uses_lines: true,
            most_minutes_a_day: None,
        };
        let described = describe(database, db.stored().await.unwrap(), &facts);
        assert_eq!(described.left_out, []);
        assert_eq!(
            described.content().unwrap(),
            "7ffe288f5e749eb6fcd8999e0f616b2589c10a29eba03d6ac8763c072a1d0d07"
        );
    }

    #[tokio::test]
    async fn rebuilding_a_table_keeps_what_refers_to_it() {
        let (dir, db) = open().await;
        add(&db, "101").await.unwrap();
        let used = new_code(&db, "101", MINUTE).await;
        let unused = new_code(&db, "101", MINUTE).await;
        pair(&db, &used).await.unwrap();
        let before = db.stored().await.unwrap().extensions;
        db.close().await;

        let (_files, migrations) = with_migration(
            "CREATE TABLE new_extensions (
                 id         TEXT    NOT NULL PRIMARY KEY,
                 number     TEXT    NOT NULL UNIQUE,
                 name       TEXT    NOT NULL,
                 language   TEXT    NOT NULL,
                 created_at INTEGER NOT NULL,
                 voicemail  INTEGER NOT NULL,
                 mail_to    TEXT,
                 mail_confirmed INTEGER NOT NULL DEFAULT 0,
                 mail_key_hash TEXT UNIQUE,
                 mail_key_expires_at INTEGER,
                 mail_recording INTEGER NOT NULL DEFAULT 0,
                 mail_link  INTEGER NOT NULL DEFAULT 1,
                 seconds    INTEGER NOT NULL DEFAULT 30,
                 then_extension TEXT REFERENCES extensions (id) ON UPDATE CASCADE,
                 then_group INTEGER REFERENCES groups (id),
                 shows      TEXT REFERENCES numbers (number) DEFERRABLE INITIALLY DEFERRED,
                 minutes_a_day INTEGER,
                 connection INTEGER REFERENCES connections (id) ON DELETE SET NULL
             ) STRICT;
             INSERT INTO new_extensions
                 (id, number, name, language, created_at, voicemail)
             SELECT id, number, name, 'en', created_at, voicemail FROM extensions;
             DROP TABLE extensions;
             ALTER TABLE new_extensions RENAME TO extensions;",
        )
        .await;
        let path = dir.path().join("test.db");
        let db = Db::open_with(&path, &migrations).await.unwrap();
        assert_eq!(db.stored().await.unwrap().extensions, before);
        assert_eq!(before[0].devices.len(), 2);
        assert!(pair(&db, &unused).await.is_ok());
        // Foreign keys are back on: what belongs to the extension goes with it.
        db.delete_extension(&Caller::admin(), &ExtensionNumber::parse("101").unwrap())
            .await
            .unwrap();
        let row = sqlx::query("SELECT count(*) FROM devices");
        let row = row.fetch_one(&db.pool).await.unwrap();
        assert_eq!(row.get::<i64, _>(0), 0);
    }

    #[tokio::test]
    async fn a_migration_that_breaks_references_stops_the_start() {
        let (dir, db) = open().await;
        add(&db, "101").await.unwrap();
        db.close().await;
        let (_files, migrations) = with_migration("DELETE FROM extensions;").await;
        let error = Db::open_with(&dir.path().join("test.db"), &migrations).await;
        let error = error.err().expect("devices without an extension");
        assert!(matches!(&error, DbError::BrokenReferences(table) if table == "devices"));
    }

    #[tokio::test]
    async fn an_extension_number_is_used_once() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        let again = add(&db, "101").await;
        assert!(
            matches!(again, Err(DbError::Taken(Taken::ByExtension))),
            "{again:?}"
        );
        let extensions = db.stored().await.unwrap().extensions;
        assert_eq!(extensions.len(), 1);
        assert_eq!(extensions[0].devices.len(), 1);
    }

    #[tokio::test]
    async fn deleting_an_extension_deletes_what_belongs_to_it() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        let used = new_code(&db, "101", MINUTE).await;
        let unused = new_code(&db, "101", MINUTE).await;
        let (_, token) = pair(&db, &used).await.unwrap();
        db.delete_extension(&Caller::admin(), &ExtensionNumber::parse("101").unwrap())
            .await
            .unwrap();
        assert!(db.device_with_token(&token).await.unwrap().is_none());
        add(&db, "101").await.unwrap();
        assert!(matches!(pair(&db, &unused).await, Err(DbError::NotFound)));
        assert_eq!(db.stored().await.unwrap().extensions[0].devices.len(), 1);
    }

    #[tokio::test]
    async fn a_code_works_once_even_when_used_at_the_same_moment() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        let code = new_code(&db, "101", MINUTE).await;
        let mut attempts = tokio::task::JoinSet::new();
        for _ in 0..20 {
            let (db, code) = (db.clone(), code.clone());
            attempts.spawn(async move { pair(&db, &code).await });
        }
        let results = attempts.join_all().await;
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert!(
            results
                .iter()
                .all(|r| matches!(r, Ok(_) | Err(DbError::NotFound)))
        );
        assert_eq!(db.stored().await.unwrap().extensions[0].devices.len(), 2);
    }

    #[tokio::test]
    async fn an_expired_code_is_refused() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        let code = new_code(&db, "101", Duration::ZERO).await;
        assert!(matches!(pair(&db, &code).await, Err(DbError::NotFound)));
    }

    #[tokio::test]
    async fn a_refused_phone_does_not_use_up_the_code() {
        let (_dir, db) = open().await;
        let desk = add(&db, "101").await.unwrap();
        for _ in 1..MAX_DEVICES_PER_EXTENSION {
            let code = new_code(&db, "101", MINUTE).await;
            pair(&db, &code).await.unwrap();
        }
        let code = new_code(&db, "101", MINUTE).await;
        assert!(matches!(
            pair(&db, &code).await,
            Err(DbError::TooManyDevices)
        ));
        db.delete_device(&Caller::admin(), &desk).await.unwrap();
        assert!(pair(&db, &code).await.is_ok());
    }

    #[tokio::test]
    async fn extensions_are_in_order_of_number() {
        let (_dir, db) = open().await;
        for number in ["1000", "20", "101"] {
            add(&db, number).await.unwrap();
        }
        let extensions = db.stored().await.unwrap().extensions;
        let numbers: Vec<&str> = extensions.iter().map(|e| e.number.as_str()).collect();
        assert_eq!(numbers, ["20", "101", "1000"]);
    }

    /// 101 has the row that is changed, and 102 must not suffer for it.
    async fn with_bad_row(change: &str, value: &str) -> Stored {
        let (_dir, db) = open().await;
        for number in ["101", "102"] {
            add(&db, number).await.unwrap();
            let code = new_code(&db, number, MINUTE).await;
            pair(&db, &code).await.unwrap();
        }
        let changed = sqlx::query(change).bind(value).execute(&db.pool);
        assert!(changed.await.unwrap().rows_affected() > 0);
        let stored = db.stored().await.unwrap();
        let other = stored.extensions.last().unwrap();
        assert_eq!(other.number.as_str(), "102");
        assert_eq!(other.devices.len(), 2);
        assert!(!stored.problems.is_empty());
        for problem in &stored.problems {
            let text = format!("{}: {}", problem.row, problem.rule);
            assert!(!text.contains('\n') && text.len() < 200, "{text}");
        }
        stored
    }

    #[tokio::test]
    async fn an_invalid_extension_is_left_out_and_the_rest_is_not() {
        for value in ["x\n[evil]", "", "0101", "1"] {
            let change = "UPDATE extensions SET number = ? WHERE number = '101'";
            assert_eq!(with_bad_row(change, value).await.extensions.len(), 1);
        }
        for value in ["", "x\n[evil]", "4F1D7C0A92BE4E35A8D6B3097C21E5F8"] {
            let change = "UPDATE extensions SET id = ? WHERE number = '101'";
            let stored = with_bad_row(change, value).await;
            assert_eq!(stored.extensions.len(), 1);
            assert_eq!(&*stored.problems[0].row, "extension 101");
        }
    }

    #[tokio::test]
    async fn a_phone_of_an_invalid_extension_can_still_be_removed() {
        for column in ["number", "id"] {
            for bad in ["'x'", "CAST(x'ff31' AS TEXT)"] {
                let (_dir, db) = open().await;
                let desk = add(&db, "101").await.unwrap();
                let change = format!("UPDATE extensions SET {column} = {bad}");
                sqlx::query(&change).execute(&db.pool).await.unwrap();
                db.delete_device(&Caller::admin(), &desk).await.unwrap();
            }
        }
    }

    /// SQLite takes any bytes for text.
    #[tokio::test]
    async fn text_that_is_not_utf8_spoils_only_its_own_row() {
        let extension = "UPDATE extensions SET {} = x'ff' || ? WHERE number = '101'";
        let device = "UPDATE devices SET {} = x'ff' || ? WHERE kind = 'desk' \
             AND extension_id = (SELECT id FROM extensions WHERE number = '101')";
        // The change, then how many extensions are left and how many phones the first one has.
        for (change, column, extensions, devices) in [
            (extension, "id", 1, 2),
            (extension, "number", 1, 2),
            (extension, "name", 2, 2),
            (device, "username", 2, 1),
            (device, "digest", 2, 1),
            (device, "name", 2, 2),
        ] {
            let stored = with_bad_row(&change.replace("{}", column), "x").await;
            assert_eq!(stored.extensions.len(), extensions, "{column}");
            assert_eq!(stored.extensions[0].devices.len(), devices, "{column}");
        }
    }

    #[tokio::test]
    async fn two_bad_ids_are_not_the_same_extension() {
        let (_dir, db) = open().await;
        for number in ["101", "102"] {
            add(&db, number).await.unwrap();
        }
        let pool = &db.pool;
        sqlx::query("PRAGMA foreign_keys = OFF")
            .execute(pool)
            .await
            .unwrap();
        for (number, id) in [("101", "x'ff'"), ("102", "x'fe'")] {
            for (table, column) in [("devices", "extension_id"), ("extensions", "id")] {
                let change = format!(
                    "UPDATE {table} SET {column} = CAST({id} AS TEXT) \
                     WHERE {column} = (SELECT id FROM extensions WHERE number = ?)"
                );
                let change = sqlx::query(&change).bind(number).execute(pool).await;
                assert_eq!(change.unwrap().rows_affected(), 1);
            }
        }
        let stored = db.stored().await.unwrap();
        let rows: Vec<&str> = stored
            .problems
            .iter()
            .map(|problem| &*problem.row)
            .collect();
        assert_eq!(rows, ["extension 101", "extension 102"]);
        assert!(stored.extensions.is_empty() && stored.has_phones);
    }

    #[tokio::test]
    async fn an_invalid_device_is_left_out_and_the_rest_is_not() {
        let where_101 = "WHERE kind = 'desk' \
             AND extension_id = (SELECT id FROM extensions WHERE number = '101')";
        // Without the last two a device could be written that calls without a password.
        for (column, value) in [
            ("username", ""),
            ("username", "x\n[evil]"),
            ("digest", ""),
            ("digest", "x"),
        ] {
            let change = format!("UPDATE devices SET {column} = ? {where_101}");
            let stored = with_bad_row(&change, value).await;
            let kinds: Vec<_> = stored.extensions[0]
                .devices
                .iter()
                .map(|d| d.kind)
                .collect();
            assert_eq!(kinds, [DeviceKind::App], "{column} {value:?}");
        }
    }

    #[tokio::test]
    async fn an_invalid_name_does_not_take_the_phones_away() {
        let change = "UPDATE extensions SET name = ? WHERE number = '101'";
        let stored = with_bad_row(change, "x\n[evil]").await;
        assert_eq!(stored.extensions[0].name.as_str(), "101");
        assert_eq!(stored.extensions[0].devices.len(), 2);

        let change = "UPDATE devices SET name = ? WHERE kind = 'mobile'";
        let stored = with_bad_row(change, "x\n[evil]").await;
        assert_eq!(stored.extensions[0].devices[1].name, None);
    }

    /// Numbers become emergency numbers over the years. Those who already have one keep it.
    #[tokio::test]
    async fn a_new_rule_for_new_numbers_leaves_existing_ones_alone() {
        let (_dir, db) = open().await;
        assert!(ExtensionNumber::parse_new("112").is_err());
        add(&db, "112").await.unwrap();
        let stored = db.stored().await.unwrap();
        assert_eq!(stored.extensions[0].number.as_str(), "112");
        assert!(stored.problems.is_empty());
    }

    #[tokio::test]
    async fn a_number_given_again_is_another_extension() {
        let (_dir, db) = open().await;
        let mut ids = Vec::new();
        for _ in 0..2 {
            add(&db, "101").await.unwrap();
            ids.push(db.stored().await.unwrap().extensions[0].id);
            let number = ExtensionNumber::parse("101").unwrap();
            db.delete_extension(&Caller::admin(), &number)
                .await
                .unwrap();
        }
        assert_ne!(ids[0], ids[1]);
    }

    #[tokio::test]
    async fn renaming_and_adding_a_phone() {
        let (_dir, db) = open().await;
        let by = Caller::admin();
        let number = ExtensionNumber::parse("101").unwrap();
        let name = DisplayName::parse("Workshop").unwrap();
        let desk = Credentials::new();
        for result in [
            db.rename_extension(&by, &number, &name).await,
            db.add_desk_phone(&by, &number, desk.device()).await,
        ] {
            assert!(matches!(result, Err(DbError::NotFound)));
        }
        add(&db, "101").await.unwrap();
        db.rename_extension(&by, &number, &name).await.unwrap();
        db.add_desk_phone(&by, &number, desk.device())
            .await
            .unwrap();
        let extension = db.stored().await.unwrap().extensions.remove(0);
        assert_eq!(extension.name, name);
        assert_eq!(extension.devices.len(), 2);
        for _ in 2..MAX_DEVICES_PER_EXTENSION {
            let desk = Credentials::new();
            db.add_desk_phone(&by, &number, desk.device())
                .await
                .unwrap();
        }
        let one_more = Credentials::new();
        let result = db.add_desk_phone(&by, &number, one_more.device()).await;
        assert!(matches!(result, Err(DbError::TooManyDevices)));
    }

    #[tokio::test]
    async fn a_database_without_phones_says_so() {
        let (_dir, db) = open().await;
        assert!(!db.stored().await.unwrap().has_phones);
        let desk = add(&db, "101").await.unwrap();
        assert!(db.stored().await.unwrap().has_phones);
        // One that cannot be read is still one.
        let bad = "UPDATE devices SET digest = 'x'";
        sqlx::query(bad).execute(&db.pool).await.unwrap();
        let stored = db.stored().await.unwrap();
        assert!(stored.extensions[0].devices.is_empty() && stored.has_phones);
        db.delete_device(&Caller::admin(), &desk).await.unwrap();
        assert!(!db.stored().await.unwrap().has_phones);
    }

    /// The engine would refuse everything for it, also the removal of a stolen phone.
    #[tokio::test]
    async fn a_change_that_breaks_a_rule_is_taken_back() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        let by = Caller::admin();
        let mut change = db.begin_site_change(&by).await.unwrap();
        for sql in [
            "INSERT INTO extensions (id, number, name, created_at) \
             VALUES ('00000000000000000000000000000102', '102', 'Kitchen', 0)",
            "INSERT INTO devices (username, extension_id, kind, digest, token_hash, \
             connection_key, created_at) \
             SELECT 'd00000000000000a1', '00000000000000000000000000000102', 'mobile', digest, \
             'x', 'x', 0 FROM devices",
        ] {
            sqlx::query(sql).execute(&mut *change.tx).await.unwrap();
        }
        let refused = change.commit().await;
        let Err(DbError::BreaksRule(broken)) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(&*broken.row, "device d00000000000000a1");
        assert_eq!(db.stored().await.unwrap().extensions.len(), 1);
    }

    #[tokio::test]
    async fn what_was_broken_before_stops_no_other_change() {
        let (_dir, db) = open().await;
        for number in ["101", "102"] {
            add(&db, number).await.unwrap();
        }
        let code = new_code(&db, "101", MINUTE).await;
        let (bad, _) = pair(&db, &code).await.unwrap();
        let change = "UPDATE devices SET connection_key = 'x' WHERE username = ?";
        let change = sqlx::query(change).bind(bad.as_str()).execute(&db.pool);
        assert_eq!(change.await.unwrap().rows_affected(), 1);

        add(&db, "103").await.unwrap();
        let stolen = db.stored().await.unwrap().extensions[1].devices[0].clone();
        let by = Caller::admin();
        db.delete_device(&by, &stolen.username).await.unwrap();
        // And it can be repaired.
        db.delete_device(&by, &bad).await.unwrap();
        assert_eq!(site::broken(db.stored().await.unwrap()).0, []);
    }
}
