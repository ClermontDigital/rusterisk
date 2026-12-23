//! The database. All SQL is in this module and in `migrations/`, and every value is a bound
//! parameter. Moving to another database should change nothing else.

use std::{
    fs::{OpenOptions, Permissions},
    io,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use sqlx::{
    ConnectOptions, Connection, Row, Sqlite, SqliteConnection, SqlitePool, Transaction,
    migrate::Migrator,
    sqlite::{
        SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow, SqliteSynchronous,
    },
};
use thiserror::Error;

use crate::{
    random,
    types::{
        DeviceKind, DeviceName, DeviceUsername, DisplayName, ExtensionNumber, Platform, PushTarget,
        SecretHash, SipDigest,
    },
};

mod audit;

use self::audit::{Action, Keep};
pub use self::audit::{Caller, Refusal, Who};

static MIGRATIONS: Migrator = sqlx::migrate!();

/// Keeps the lines in Asterisk's files short, and one extension from ringing without end.
pub const MAX_DEVICES_PER_EXTENSION: i64 = 10;

#[derive(Debug, Error)]
pub enum DbError {
    #[error("not found")]
    NotFound,
    #[error("already exists")]
    AlreadyExists,
    #[error("the extension has as many devices as it can have")]
    TooManyDevices,
    #[error("cannot create the database file: {0}")]
    Create(#[from] io::Error),
    #[error("cannot prepare the database: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("the table {0} refers to rows that do not exist. Restore the database from a backup")]
    BrokenReferences(String),
    #[error("database: {0}")]
    Sql(#[from] sqlx::Error),
    /// Someone changed the database by hand, or an update changed a rule.
    #[error("the database holds an invalid {0}")]
    Corrupt(&'static str),
}

pub struct NewDevice<'a> {
    pub username: &'a DeviceUsername,
    pub digest: &'a SipDigest,
}

pub struct NewMobile<'a> {
    pub device: NewDevice<'a>,
    pub name: &'a DeviceName,
    pub platform: Platform,
    pub token_hash: &'a SecretHash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extension {
    pub number: ExtensionNumber,
    pub name: DisplayName,
    pub devices: Vec<Device>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub username: DeviceUsername,
    pub kind: DeviceKind,
    pub name: Option<DeviceName>,
    pub platform: Option<Platform>,
    pub digest: SipDigest,
    pub created_at: SystemTime,
}

/// What is stored, as far as it is valid. One bad row must not keep the rest from Asterisk: the
/// next change may be the removal of a stolen phone.
#[derive(Debug, Default)]
pub struct Stored {
    pub extensions: Vec<Extension>,
    /// What was left out or replaced, for the log.
    pub problems: Vec<String>,
}

#[derive(Clone)]
pub struct Db {
    pool: SqlitePool,
    keep: Keep,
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
        let pool = SqlitePoolOptions::new()
            // Changes take milliseconds, so nothing gains from more, and none has to wait for a
            // lock that another one holds.
            .max_connections(1)
            .connect_with(options(path).foreign_keys(true))
            .await?;
        Ok(Self {
            pool,
            keep: Keep::default(),
        })
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }

    /// Starts a change. It takes its place in the queue of writers at once: SQLite does not wait
    /// when something that has already been reading wants to write, but fails.
    async fn begin(&self) -> Result<Transaction<'static, Sqlite>, DbError> {
        Ok(self.pool.begin_with("BEGIN IMMEDIATE").await?)
    }

    /// Adds an extension with one desk phone.
    pub async fn create_extension(
        &self,
        by: &Caller,
        number: &ExtensionNumber,
        name: &DisplayName,
        desk: NewDevice<'_>,
    ) -> Result<(), DbError> {
        let id = format!("e{}", random::hex::<8>());
        let mut tx = self.begin().await?;
        sqlx::query("INSERT INTO extensions (id, number, name, created_at) VALUES (?, ?, ?, ?)")
            .bind(&id)
            .bind(number.as_str())
            .bind(name.as_str())
            .bind(unix_seconds(SystemTime::now()))
            .execute(&mut *tx)
            .await
            .map_err(already_exists)?;
        add_device(&mut tx, &id, &desk, None).await?;
        let (number, device) = (number.as_str(), Some(desk.username));
        self.record(&mut tx, by, Action::CreateExtension, number, device)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Every extension in order of number, each with its desk phones first.
    pub async fn extensions(&self) -> Result<Stored, DbError> {
        // One statement, so the answer is one moment in time.
        let rows = sqlx::query(
            "SELECT e.id, e.number, e.name AS display_name, \
                    d.username, d.kind, d.name AS device_name, d.platform, d.digest, d.created_at \
             FROM extensions e LEFT JOIN devices d ON d.extension_id = e.id \
             ORDER BY length(e.number), e.number, d.kind, d.created_at, d.username",
        )
        .fetch_all(&self.pool)
        .await?;

        let mut stored = Stored::default();
        let mut current: Option<(String, Option<Extension>)> = None;
        for row in &rows {
            let id: &str = row.try_get("id")?;
            if current.as_ref().is_none_or(|(last, _)| last != id) {
                stored
                    .extensions
                    .extend(current.take().and_then(|(_, e)| e));
                let extension = extension_from(row, id, &mut stored.problems)?;
                current = Some((id.to_owned(), extension));
            }
            if let Some((_, Some(extension))) = &mut current {
                extension
                    .devices
                    .extend(device_from(row, &mut stored.problems)?);
            }
        }
        stored.extensions.extend(current.and_then(|(_, e)| e));
        Ok(stored)
    }

    pub async fn rename_extension(
        &self,
        by: &Caller,
        number: &ExtensionNumber,
        name: &DisplayName,
    ) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        let result = sqlx::query("UPDATE extensions SET name = ? WHERE number = ?")
            .bind(name.as_str())
            .bind(number.as_str())
            .execute(&mut *tx)
            .await?;
        found(result.rows_affected())?;
        let action = Action::RenameExtension;
        self.record(&mut tx, by, action, number.as_str(), None)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn delete_extension(
        &self,
        by: &Caller,
        number: &ExtensionNumber,
    ) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        let result = sqlx::query("DELETE FROM extensions WHERE number = ?")
            .bind(number.as_str())
            .execute(&mut *tx)
            .await?;
        found(result.rows_affected())?;
        let action = Action::DeleteExtension;
        self.record(&mut tx, by, action, number.as_str(), None)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn add_desk_phone(
        &self,
        by: &Caller,
        number: &ExtensionNumber,
        desk: NewDevice<'_>,
    ) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        let row = sqlx::query("SELECT id FROM extensions WHERE number = ?")
            .bind(number.as_str())
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(DbError::NotFound)?;
        add_device(&mut tx, row.try_get("id")?, &desk, None).await?;
        let (number, device) = (number.as_str(), Some(desk.username));
        self.record(&mut tx, by, Action::AddDeskPhone, number, device)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn create_pairing_code(
        &self,
        by: &Caller,
        number: &ExtensionNumber,
        code: &SecretHash,
        expires_at: SystemTime,
    ) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        sqlx::query("DELETE FROM pairing_codes WHERE expires_at <= ?")
            .bind(unix_seconds(SystemTime::now()))
            .execute(&mut *tx)
            .await?;
        let result = sqlx::query(
            "INSERT INTO pairing_codes (code_hash, extension_id, expires_at) \
             SELECT ?, id, ? FROM extensions WHERE number = ?",
        )
        .bind(code.to_hex())
        .bind(unix_seconds(expires_at))
        .bind(number.as_str())
        .execute(&mut *tx)
        .await?;
        found(result.rows_affected())?;
        self.record(&mut tx, by, Action::OfferPairing, number.as_str(), None)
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
        let mut tx = self.begin().await?;
        // Finding the code and using it up is one statement, so only one request can have it.
        let row = sqlx::query(
            "DELETE FROM pairing_codes WHERE code_hash = ? AND expires_at > ? \
             RETURNING extension_id",
        )
        .bind(code.to_hex())
        .bind(unix_seconds(SystemTime::now()))
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(DbError::NotFound)?;
        let id: &str = row.try_get("extension_id")?;
        let extension = sqlx::query("SELECT number, name FROM extensions WHERE id = ?")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        let number = ExtensionNumber::parse(extension.try_get("number")?)
            .map_err(|_| DbError::Corrupt("extension number"))?;
        let name = DisplayName::parse(extension.try_get("name")?)
            .map_err(|_| DbError::Corrupt("extension name"))?;
        add_device(&mut tx, id, &mobile.device, Some(&mobile)).await?;
        let device = Some(mobile.device.username);
        self.record(&mut tx, by, Action::Pair, number.as_str(), device)
            .await?;
        tx.commit().await?;
        Ok((number, name))
    }

    pub async fn device_with_token(
        &self,
        token: &SecretHash,
    ) -> Result<Option<DeviceUsername>, DbError> {
        sqlx::query("SELECT username FROM devices WHERE token_hash = ?")
            .bind(token.to_hex())
            .fetch_optional(&self.pool)
            .await?
            .map(|row| {
                DeviceUsername::parse(row.try_get("username")?)
                    .map_err(|_| DbError::Corrupt("device username"))
            })
            .transpose()
    }

    pub async fn set_push_target(
        &self,
        username: &DeviceUsername,
        target: &PushTarget,
    ) -> Result<(), DbError> {
        let result = sqlx::query(
            "UPDATE devices SET push_provider = ?, push_token = ?, push_environment = ? \
             WHERE username = ?",
        )
        .bind(target.provider())
        .bind(target.token())
        .bind(target.environment())
        .bind(username.as_str())
        .execute(&self.pool)
        .await?;
        found(result.rows_affected())
    }

    pub async fn delete_device(
        &self,
        by: &Caller,
        username: &DeviceUsername,
    ) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        let row = sqlx::query(
            "SELECT number FROM extensions \
             WHERE id = (SELECT extension_id FROM devices WHERE username = ?)",
        )
        .bind(username.as_str())
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(DbError::NotFound)?;
        sqlx::query("DELETE FROM devices WHERE username = ?")
            .bind(username.as_str())
            .execute(&mut *tx)
            .await?;
        let (number, device) = (row.try_get("number")?, Some(username));
        self.record(&mut tx, by, Action::DeleteDevice, number, device)
            .await?;
        tx.commit().await?;
        Ok(())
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
    migrations.run(&mut connection).await?;
    let broken = sqlx::query("PRAGMA foreign_key_check")
        .fetch_optional(&mut connection)
        .await?;
    if let Some(row) = broken {
        return Err(DbError::BrokenReferences(row.try_get("table")?));
    }
    connection.close().await?;
    Ok(())
}

/// Adds a desk phone, or a mobile phone when its details are given.
async fn add_device(
    connection: &mut SqliteConnection,
    extension_id: &str,
    device: &NewDevice<'_>,
    mobile: Option<&NewMobile<'_>>,
) -> Result<(), DbError> {
    let row = sqlx::query("SELECT count(*) AS devices FROM devices WHERE extension_id = ?")
        .bind(extension_id)
        .fetch_one(&mut *connection)
        .await?;
    if row.try_get::<i64, _>("devices")? >= MAX_DEVICES_PER_EXTENSION {
        return Err(DbError::TooManyDevices);
    }
    let kind = if mobile.is_some() {
        DeviceKind::Mobile
    } else {
        DeviceKind::Desk
    };
    sqlx::query(
        "INSERT INTO devices \
         (username, extension_id, kind, name, platform, digest, token_hash, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(device.username.as_str())
    .bind(extension_id)
    .bind(kind.as_str())
    .bind(mobile.map(|m| m.name.as_str()))
    .bind(mobile.map(|m| m.platform.as_str()))
    .bind(device.digest.expose())
    .bind(mobile.map(|m| m.token_hash.to_hex()))
    .bind(unix_seconds(SystemTime::now()))
    .execute(connection)
    .await?;
    Ok(())
}

/// `None` when Asterisk cannot be given this extension.
fn extension_from(
    row: &SqliteRow,
    id: &str,
    problems: &mut Vec<String>,
) -> Result<Option<Extension>, DbError> {
    let Ok(number) = ExtensionNumber::parse(row.try_get("number")?) else {
        problems.push(format!("left out extension {id:?}: invalid number"));
        return Ok(None);
    };
    let name = match DisplayName::parse(row.try_get("display_name")?) {
        Ok(name) => name,
        // Better that callers see a number than that nobody can call.
        Err(_) => {
            problems.push(format!("extension {id:?} shows its number: invalid name"));
            DisplayName::from(&number)
        }
    };
    Ok(Some(Extension {
        number,
        name,
        devices: Vec::new(),
    }))
}

/// `None` when Asterisk cannot be given this device, or the row is an extension without devices.
fn device_from(row: &SqliteRow, problems: &mut Vec<String>) -> Result<Option<Device>, DbError> {
    let Some(stored_username) = row.try_get::<Option<&str>, _>("username")? else {
        return Ok(None);
    };
    let mut problem = |what| problems.push(format!("{what} of device {stored_username:?}"));
    let Ok(username) = DeviceUsername::parse(stored_username) else {
        problem("left out: invalid username");
        return Ok(None);
    };
    let Ok(digest) = SipDigest::parse(row.try_get("digest")?) else {
        problem("left out: invalid password digest");
        return Ok(None);
    };
    let Some(kind) = DeviceKind::parse(row.try_get("kind")?) else {
        problem("left out: invalid kind");
        return Ok(None);
    };
    // Asterisk is not told these two.
    let name = row.try_get::<Option<&str>, _>("device_name")?;
    let name = name.and_then(|name| {
        let parsed = DeviceName::parse(name);
        parsed
            .inspect_err(|_| problem("not shown: invalid name"))
            .ok()
    });
    let platform = row.try_get::<Option<&str>, _>("platform")?;
    Ok(Some(Device {
        username,
        kind,
        name,
        platform: platform.and_then(|platform| Platform::parse(platform).ok()),
        digest,
        created_at: from_unix_seconds(row.try_get("created_at")?),
    }))
}

fn already_exists(error: sqlx::Error) -> DbError {
    match &error {
        sqlx::Error::Database(inner) if inner.is_unique_violation() => DbError::AlreadyExists,
        _ => DbError::Sql(error),
    }
}

fn found(rows: u64) -> Result<(), DbError> {
    if rows == 0 {
        Err(DbError::NotFound)
    } else {
        Ok(())
    }
}

fn unix_seconds(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_secs()).ok())
        .unwrap_or(0)
}

fn from_unix_seconds(seconds: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(u64::try_from(seconds).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::types::{DeviceToken, PairingCode, SipPassword};

    struct Credentials {
        username: DeviceUsername,
        digest: SipDigest,
    }

    impl Credentials {
        fn new() -> Self {
            let username = DeviceUsername::generate();
            let digest = SipDigest::new(&username, &SipPassword::generate());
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

    pub(super) async fn add(db: &Db, number: &str) -> Result<DeviceUsername, DbError> {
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
    ) -> Result<(DeviceUsername, SecretHash), DbError> {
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
            copy.extensions().await.unwrap().extensions,
            db.extensions().await.unwrap().extensions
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

    #[tokio::test]
    async fn rebuilding_a_table_keeps_what_refers_to_it() {
        let (dir, db) = open().await;
        add(&db, "101").await.unwrap();
        let used = new_code(&db, "101", MINUTE).await;
        let unused = new_code(&db, "101", MINUTE).await;
        pair(&db, &used).await.unwrap();
        let before = db.extensions().await.unwrap().extensions;
        db.close().await;

        let (_files, migrations) = with_migration(
            "CREATE TABLE new_extensions (
                 id         TEXT    NOT NULL PRIMARY KEY,
                 number     TEXT    NOT NULL UNIQUE,
                 name       TEXT    NOT NULL,
                 language   TEXT    NOT NULL,
                 created_at INTEGER NOT NULL
             ) STRICT;
             INSERT INTO new_extensions SELECT id, number, name, 'en', created_at FROM extensions;
             DROP TABLE extensions;
             ALTER TABLE new_extensions RENAME TO extensions;",
        )
        .await;
        let path = dir.path().join("test.db");
        let db = Db::open_with(&path, &migrations).await.unwrap();
        assert_eq!(db.extensions().await.unwrap().extensions, before);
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
        assert!(matches!(add(&db, "101").await, Err(DbError::AlreadyExists)));
        let extensions = db.extensions().await.unwrap().extensions;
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
        assert_eq!(
            db.extensions().await.unwrap().extensions[0].devices.len(),
            1
        );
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
        assert_eq!(
            db.extensions().await.unwrap().extensions[0].devices.len(),
            2
        );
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
        let extensions = db.extensions().await.unwrap().extensions;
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
        let stored = db.extensions().await.unwrap();
        let other = stored.extensions.last().unwrap();
        assert_eq!(other.number.as_str(), "102");
        assert_eq!(other.devices.len(), 2);
        assert!(!stored.problems.is_empty());
        assert!(stored.problems.iter().all(|text| !text.contains('\n')));
        stored
    }

    #[tokio::test]
    async fn an_invalid_extension_is_left_out_and_the_rest_is_not() {
        for value in ["x\n[evil]", "", "0101", "1"] {
            let change = "UPDATE extensions SET number = ? WHERE number = '101'";
            assert_eq!(with_bad_row(change, value).await.extensions.len(), 1);
        }
    }

    #[tokio::test]
    async fn a_phone_of_an_invalid_extension_can_still_be_removed() {
        let (_dir, db) = open().await;
        let desk = add(&db, "101").await.unwrap();
        sqlx::query("UPDATE extensions SET number = 'x'")
            .execute(&db.pool)
            .await
            .unwrap();
        db.delete_device(&Caller::admin(), &desk).await.unwrap();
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
            assert_eq!(kinds, [DeviceKind::Mobile], "{column} {value:?}");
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
        let stored = db.extensions().await.unwrap();
        assert_eq!(stored.extensions[0].number.as_str(), "112");
        assert!(stored.problems.is_empty());
    }

    #[tokio::test]
    async fn a_number_given_again_is_another_extension() {
        let (_dir, db) = open().await;
        let mut ids = Vec::new();
        for _ in 0..2 {
            add(&db, "101").await.unwrap();
            let row = sqlx::query("SELECT id FROM extensions");
            let row = row.fetch_one(&db.pool).await.unwrap();
            ids.push(row.get::<String, _>("id"));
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
        let extension = db.extensions().await.unwrap().extensions.remove(0);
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
}
