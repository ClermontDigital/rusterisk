//! The database. All SQL is in this file and in `migrations/`, and every value is a bound
//! parameter. Moving to another database should change nothing else.

use std::{
    fs::OpenOptions,
    io,
    os::unix::fs::OpenOptionsExt,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use sqlx::{
    ConnectOptions, Row, SqlitePool,
    sqlite::{
        SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow, SqliteSynchronous,
    },
};
use thiserror::Error;

use crate::types::{
    DeviceKind, DeviceName, DeviceUsername, DisplayName, ExtensionNumber, Platform, PushTarget,
    Realm, SecretHash, SipDigest,
};

/// All of an extension's devices share one line in a file that Asterisk reads with a fixed buffer.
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
    #[error("database: {0}")]
    Sql(#[from] sqlx::Error),
    /// Someone changed the database by hand. Better to stop than to pass the value on.
    #[error("the database holds an invalid {0}")]
    Corrupt(&'static str),
}

pub struct NewDevice<'a> {
    pub username: &'a DeviceUsername,
    pub realm: &'a Realm,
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
    pub realm: Realm,
    pub digest: SipDigest,
}

#[derive(Clone)]
pub struct Db {
    pool: SqlitePool,
}

impl Db {
    /// Opens the database, creates it if needed, and brings its tables up to date.
    pub async fn open(path: &Path) -> Result<Self, DbError> {
        // SQLite would create the file readable by everyone. Its side files copy this mode.
        OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)?;
        let options = SqliteConnectOptions::new()
            .filename(path)
            .journal_mode(SqliteJournalMode::Wal)
            // Passwords are shown once, so an answered request must survive a power cut.
            .synchronous(SqliteSynchronous::Full)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5))
            // The container has nowhere to write temporary files.
            .pragma("temp_store", "memory")
            .disable_statement_logging();
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(options)
            .await?;
        sqlx::migrate!().run(&pool).await?;
        Ok(Self { pool })
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }

    /// Adds an extension with one desk phone.
    pub async fn create_extension(
        &self,
        number: &ExtensionNumber,
        name: &DisplayName,
        desk: NewDevice<'_>,
    ) -> Result<(), DbError> {
        let now = unix_seconds(SystemTime::now());
        let mut tx = self.pool.begin().await?;
        sqlx::query("INSERT INTO extensions (number, name, created_at) VALUES (?, ?, ?)")
            .bind(number.as_str())
            .bind(name.as_str())
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(already_exists)?;
        sqlx::query(
            "INSERT INTO devices (username, extension, kind, realm, digest, created_at) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(desk.username.as_str())
        .bind(number.as_str())
        .bind(DeviceKind::Desk.as_str())
        .bind(desk.realm.as_str())
        .bind(desk.digest.expose())
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Every extension in order of number, each with its desk phones first.
    pub async fn extensions(&self) -> Result<Vec<Extension>, DbError> {
        // One statement, so the answer is one moment in time.
        let rows = sqlx::query(
            "SELECT e.number, e.name AS display_name, \
                    d.username, d.kind, d.name AS device_name, d.platform, d.realm, d.digest \
             FROM extensions e LEFT JOIN devices d ON d.extension = e.number \
             ORDER BY length(e.number), e.number, d.kind, d.created_at, d.username",
        )
        .fetch_all(&self.pool)
        .await?;

        let mut extensions: Vec<Extension> = Vec::new();
        for row in rows {
            let number = ExtensionNumber::parse(row.try_get("number")?)
                .map_err(|_| DbError::Corrupt("extension number"))?;
            if extensions.last().is_none_or(|last| last.number != number) {
                extensions.push(Extension {
                    number,
                    name: DisplayName::parse(row.try_get("display_name")?)
                        .map_err(|_| DbError::Corrupt("extension name"))?,
                    devices: Vec::new(),
                });
            }
            if let (Some(device), Some(extension)) = (device_from(&row)?, extensions.last_mut()) {
                extension.devices.push(device);
            }
        }
        Ok(extensions)
    }

    pub async fn delete_extension(&self, number: &ExtensionNumber) -> Result<(), DbError> {
        let result = sqlx::query("DELETE FROM extensions WHERE number = ?")
            .bind(number.as_str())
            .execute(&self.pool)
            .await?;
        found(result.rows_affected())
    }

    pub async fn create_pairing_code(
        &self,
        number: &ExtensionNumber,
        code: &SecretHash,
        expires_at: SystemTime,
    ) -> Result<(), DbError> {
        sqlx::query("DELETE FROM pairing_codes WHERE expires_at <= ?")
            .bind(unix_seconds(SystemTime::now()))
            .execute(&self.pool)
            .await?;
        let result = sqlx::query(
            "INSERT INTO pairing_codes (code_hash, extension, expires_at) \
             SELECT ?, number, ? FROM extensions WHERE number = ?",
        )
        .bind(code.to_hex())
        .bind(unix_seconds(expires_at))
        .bind(number.as_str())
        .execute(&self.pool)
        .await?;
        found(result.rows_affected())
    }

    /// Uses up a pairing code and adds the phone that presented it, or does neither.
    pub async fn pair(
        &self,
        code: &SecretHash,
        mobile: NewMobile<'_>,
    ) -> Result<(ExtensionNumber, DisplayName), DbError> {
        let now = unix_seconds(SystemTime::now());
        let mut tx = self.pool.begin().await?;
        // Finding the code and using it up is one statement, so only one request can have it.
        let row = sqlx::query(
            "DELETE FROM pairing_codes WHERE code_hash = ? AND expires_at > ? RETURNING extension",
        )
        .bind(code.to_hex())
        .bind(now)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(DbError::NotFound)?;
        let number = ExtensionNumber::parse(row.try_get("extension")?)
            .map_err(|_| DbError::Corrupt("extension number"))?;

        let row = sqlx::query(
            "SELECT name, (SELECT count(*) FROM devices WHERE extension = number) AS devices \
             FROM extensions WHERE number = ?",
        )
        .bind(number.as_str())
        .fetch_one(&mut *tx)
        .await?;
        if row.try_get::<i64, _>("devices")? >= MAX_DEVICES_PER_EXTENSION {
            return Err(DbError::TooManyDevices);
        }
        let name = DisplayName::parse(row.try_get("name")?)
            .map_err(|_| DbError::Corrupt("extension name"))?;

        sqlx::query(
            "INSERT INTO devices \
             (username, extension, kind, name, platform, realm, digest, token_hash, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(mobile.device.username.as_str())
        .bind(number.as_str())
        .bind(DeviceKind::Mobile.as_str())
        .bind(mobile.name.as_str())
        .bind(mobile.platform.as_str())
        .bind(mobile.device.realm.as_str())
        .bind(mobile.device.digest.expose())
        .bind(mobile.token_hash.to_hex())
        .bind(now)
        .execute(&mut *tx)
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

    pub async fn delete_device(&self, username: &DeviceUsername) -> Result<(), DbError> {
        let result = sqlx::query("DELETE FROM devices WHERE username = ?")
            .bind(username.as_str())
            .execute(&self.pool)
            .await?;
        found(result.rows_affected())
    }
}

/// `None` when the row is an extension that has no devices.
fn device_from(row: &SqliteRow) -> Result<Option<Device>, DbError> {
    let Some(username) = row.try_get::<Option<&str>, _>("username")? else {
        return Ok(None);
    };
    Ok(Some(Device {
        username: DeviceUsername::parse(username)
            .map_err(|_| DbError::Corrupt("device username"))?,
        kind: DeviceKind::parse(row.try_get("kind")?).ok_or(DbError::Corrupt("device kind"))?,
        name: row
            .try_get::<Option<&str>, _>("device_name")?
            .map(DeviceName::parse)
            .transpose()
            .map_err(|_| DbError::Corrupt("device name"))?,
        platform: row
            .try_get::<Option<&str>, _>("platform")?
            .map(Platform::parse)
            .transpose()
            .map_err(|_| DbError::Corrupt("platform"))?,
        realm: Realm::parse(row.try_get("realm")?).map_err(|_| DbError::Corrupt("realm"))?,
        digest: SipDigest::parse(row.try_get("digest")?)
            .map_err(|_| DbError::Corrupt("password digest"))?,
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

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use tempfile::TempDir;

    use super::*;
    use crate::types::{DeviceToken, PairingCode, SipPassword};

    struct Credentials {
        username: DeviceUsername,
        realm: Realm,
        digest: SipDigest,
    }

    impl Credentials {
        fn new() -> Self {
            let username = DeviceUsername::generate();
            let realm = Realm::parse("rusterisk").unwrap();
            let digest = SipDigest::new(&username, &realm, &SipPassword::generate());
            Self {
                username,
                realm,
                digest,
            }
        }

        fn device(&self) -> NewDevice<'_> {
            NewDevice {
                username: &self.username,
                realm: &self.realm,
                digest: &self.digest,
            }
        }
    }

    async fn open() -> (TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("test.db")).await.unwrap();
        (dir, db)
    }

    async fn add(db: &Db, number: &str) -> Result<DeviceUsername, DbError> {
        let desk = Credentials::new();
        let number = ExtensionNumber::parse(number).unwrap();
        let name = DisplayName::parse("Reception").unwrap();
        db.create_extension(&number, &name, desk.device()).await?;
        Ok(desk.username)
    }

    async fn new_code(db: &Db, number: &str, life: Duration) -> SecretHash {
        let code = SecretHash::of(PairingCode::generate().expose());
        let number = ExtensionNumber::parse(number).unwrap();
        db.create_pairing_code(&number, &code, SystemTime::now() + life)
            .await
            .unwrap();
        code
    }

    async fn pair(db: &Db, code: &SecretHash) -> Result<(DeviceUsername, SecretHash), DbError> {
        let phone = Credentials::new();
        let token_hash = SecretHash::of(DeviceToken::generate().expose());
        db.pair(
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
    async fn settings_are_on_and_files_are_private() {
        let (dir, db) = open().await;
        add(&db, "101").await.unwrap();
        let mut connections = Vec::new();
        for _ in 0..4 {
            connections.push(db.pool.acquire().await.unwrap());
        }
        for connection in &mut connections {
            for (pragma, expected) in [("foreign_keys", "1"), ("journal_mode", "wal")] {
                let sql = format!("SELECT CAST({pragma} AS TEXT) AS value FROM pragma_{pragma}");
                let row = sqlx::query(&sql)
                    .fetch_one(&mut **connection)
                    .await
                    .unwrap();
                assert_eq!(row.get::<&str, _>("value"), expected, "{pragma}");
            }
        }
        let mut files = 0;
        for entry in std::fs::read_dir(dir.path()).unwrap() {
            let entry = entry.unwrap();
            let mode = entry.metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{:?}", entry.file_name());
            files += 1;
        }
        assert_eq!(files, 3, "the database and its two side files");
    }

    #[tokio::test]
    async fn an_extension_number_is_used_once() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        assert!(matches!(add(&db, "101").await, Err(DbError::AlreadyExists)));
        let extensions = db.extensions().await.unwrap();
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
        db.delete_extension(&ExtensionNumber::parse("101").unwrap())
            .await
            .unwrap();
        assert!(db.device_with_token(&token).await.unwrap().is_none());
        add(&db, "101").await.unwrap();
        assert!(matches!(pair(&db, &unused).await, Err(DbError::NotFound)));
        assert_eq!(db.extensions().await.unwrap()[0].devices.len(), 1);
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
        assert_eq!(db.extensions().await.unwrap()[0].devices.len(), 2);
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
        db.delete_device(&desk).await.unwrap();
        assert!(pair(&db, &code).await.is_ok());
    }

    #[tokio::test]
    async fn extensions_are_in_order_of_number() {
        let (_dir, db) = open().await;
        for number in ["1000", "20", "101"] {
            add(&db, number).await.unwrap();
        }
        let extensions = db.extensions().await.unwrap();
        let numbers: Vec<&str> = extensions.iter().map(|e| e.number.as_str()).collect();
        assert_eq!(numbers, ["20", "101", "1000"]);
    }

    #[tokio::test]
    async fn values_changed_by_hand_are_not_passed_on() {
        for (change, value, what) in [
            (
                "UPDATE extensions SET name = ?",
                "x\n[evil]",
                "extension name",
            ),
            ("UPDATE devices SET username = ?", "", "device username"),
            ("UPDATE devices SET realm = ?", "", "realm"),
            // Without these a device could be written that calls without a password.
            ("UPDATE devices SET digest = ?", "", "password digest"),
            ("UPDATE devices SET digest = ?", "x", "password digest"),
        ] {
            let (_dir, db) = open().await;
            add(&db, "101").await.unwrap();
            sqlx::query(change)
                .bind(value)
                .execute(&db.pool)
                .await
                .unwrap();
            match db.extensions().await {
                Err(DbError::Corrupt(found)) => assert_eq!(found, what),
                other => panic!("{what}: {other:?}"),
            }
        }
    }
}
