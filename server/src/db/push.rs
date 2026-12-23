//! What is needed to wake the phones of an extension.

use std::time::{SystemTime, UNIX_EPOCH};

use sqlx::{Row, sqlite::SqliteRow};
use tracing::warn;

use super::{Db, DbError, found};
use crate::types::{DeviceUsername, ExtensionNumber, PushTarget};

/// A phone that can be woken, as it was when this was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sleeper {
    pub device: DeviceUsername,
    pub target: PushTarget,
    set_at: i64,
}

impl Db {
    /// Takes the token away from every other device. A phone that was erased and paired again can
    /// get its old token back, and calls to its former extension must not wake it then.
    ///
    /// Nobody can silence someone else's phone with this, because they would have to know its
    /// token. That is a secret between the phone, this server, and Apple or Google. No answer and
    /// no log ever has it.
    pub async fn set_push_target(
        &self,
        username: &DeviceUsername,
        target: &PushTarget,
    ) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        sqlx::query(
            "UPDATE devices \
             SET push_provider = NULL, push_token = NULL, push_environment = NULL \
             WHERE push_provider = ? AND push_token = ? AND username != ?",
        )
        .bind(target.provider())
        .bind(target.token())
        .bind(username.as_str())
        .execute(&mut *tx)
        .await?;
        let result = sqlx::query(
            "UPDATE devices SET push_provider = ?, push_token = ?, push_environment = ?, \
             push_set_at = ? WHERE username = ?",
        )
        .bind(target.provider())
        .bind(target.token())
        .bind(target.environment())
        .bind(unix_millis(SystemTime::now()))
        .bind(username.as_str())
        .execute(&mut *tx)
        .await?;
        found(result.rows_affected())?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn sleepers(&self, extension: &ExtensionNumber) -> Result<Vec<Sleeper>, DbError> {
        let rows = sqlx::query(
            "SELECT username, push_provider, push_token, push_environment, push_set_at \
             FROM devices WHERE push_token IS NOT NULL \
             AND extension_id = (SELECT id FROM extensions WHERE number = ?)",
        )
        .bind(extension.as_str())
        .fetch_all(&self.pool)
        .await?;
        let sleepers: Vec<Sleeper> = rows.iter().filter_map(sleeper_from).collect();
        // One bad row must not keep the other phones asleep.
        if sleepers.len() < rows.len() {
            let invalid = rows.len() - sleepers.len();
            warn!(invalid, "some phones cannot be woken: invalid push target");
        }
        Ok(sleepers)
    }

    /// Forgets a token that no longer works, unless the phone has sent one since: since it was
    /// read, or since it stopped working if that is known. Says if it did.
    pub async fn forget_push_target(
        &self,
        sleeper: &Sleeper,
        dead_since: Option<SystemTime>,
    ) -> Result<bool, DbError> {
        let result = sqlx::query(
            "UPDATE devices \
             SET push_provider = NULL, push_token = NULL, push_environment = NULL \
             WHERE username = ? AND push_token = ? AND push_set_at = ? AND push_set_at <= ?",
        )
        .bind(sleeper.device.as_str())
        .bind(sleeper.target.token())
        .bind(sleeper.set_at)
        .bind(dead_since.map_or(i64::MAX, unix_millis))
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn extension_of(
        &self,
        device: &DeviceUsername,
    ) -> Result<Option<ExtensionNumber>, DbError> {
        sqlx::query(
            "SELECT number FROM extensions \
             WHERE id = (SELECT extension_id FROM devices WHERE username = ?)",
        )
        .bind(device.as_str())
        .fetch_optional(&self.pool)
        .await?
        .map(|row| {
            ExtensionNumber::parse(row.try_get("number")?)
                .map_err(|_| DbError::Corrupt("extension number"))
        })
        .transpose()
    }
}

fn sleeper_from(row: &SqliteRow) -> Option<Sleeper> {
    let text = |column| row.try_get::<&str, _>(column).ok();
    let (provider, token) = (text("push_provider")?, text("push_token")?);
    Some(Sleeper {
        device: DeviceUsername::parse(text("username")?).ok()?,
        target: PushTarget::parse(provider, token, text("push_environment")?).ok()?,
        set_at: row.try_get("push_set_at").ok()?,
    })
}

fn unix_millis(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_millis()).ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::{slice, time::Duration};

    use super::{
        super::tests::{add, new_code, open, pair},
        *,
    };

    const MINUTE: Duration = Duration::from_secs(60);

    fn number(text: &str) -> ExtensionNumber {
        ExtensionNumber::parse(text).unwrap()
    }

    fn target(digit: char) -> PushTarget {
        let token: String = std::iter::repeat_n(digit, 64).collect();
        PushTarget::parse("apns", &token, "production").unwrap()
    }

    async fn phone(db: &Db, extension: &str) -> DeviceUsername {
        let code = new_code(db, extension, MINUTE).await;
        pair(db, &code).await.unwrap().0
    }

    #[tokio::test]
    async fn only_phones_of_the_extension_with_a_token_are_woken() {
        let (_dir, db) = open().await;
        for extension in ["101", "102"] {
            add(&db, extension).await.unwrap();
        }
        let first = phone(&db, "101").await;
        let _no_token = phone(&db, "101").await;
        let other = phone(&db, "102").await;
        db.set_push_target(&first, &target('a')).await.unwrap();
        db.set_push_target(&other, &target('b')).await.unwrap();
        let sleepers = db.sleepers(&number("101")).await.unwrap();
        assert_eq!(sleepers.len(), 1);
        assert_eq!(sleepers[0].device, first);
        assert_eq!(sleepers[0].target, target('a'));
        assert!(db.sleepers(&number("103")).await.unwrap().is_empty());
        assert_eq!(db.extension_of(&other).await.unwrap(), Some(number("102")));
        let nobody = DeviceUsername::generate();
        assert_eq!(db.extension_of(&nobody).await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_token_belongs_to_the_last_device_that_sent_it() {
        let (_dir, db) = open().await;
        for extension in ["101", "102"] {
            add(&db, extension).await.unwrap();
        }
        let before = phone(&db, "101").await;
        let bystander = phone(&db, "101").await;
        db.set_push_target(&before, &target('a')).await.unwrap();
        db.set_push_target(&bystander, &target('b')).await.unwrap();
        let old = db.sleepers(&number("101")).await.unwrap();
        // Someone who is no longer there changes nothing.
        let nobody = DeviceUsername::generate();
        let result = db.set_push_target(&nobody, &target('a')).await;
        assert!(matches!(result, Err(DbError::NotFound)));
        assert_eq!(db.sleepers(&number("101")).await.unwrap(), old);

        // The same phone, erased and paired again with another extension.
        let after = phone(&db, "102").await;
        db.set_push_target(&after, &target('A')).await.unwrap();
        let devices = async |extension| {
            let sleepers = db.sleepers(&number(extension)).await.unwrap();
            sleepers.into_iter().map(|s| s.device).collect::<Vec<_>>()
        };
        assert_eq!(devices("101").await, [bystander]);
        assert_eq!(devices("102").await, slice::from_ref(&after));
        // Sending it again does not take it away from the phone itself.
        db.set_push_target(&after, &target('a')).await.unwrap();
        assert_eq!(devices("102").await, [after]);
    }

    #[tokio::test]
    async fn one_bad_row_does_not_keep_other_phones_asleep() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        for digit in ['a', 'b', 'c'] {
            let device = phone(&db, "101").await;
            db.set_push_target(&device, &target(digit)).await.unwrap();
        }
        for (old, bad) in [('a', "'../../x'"), ('b', "CAST(x'ff41' AS TEXT)")] {
            let sql = format!("UPDATE devices SET push_token = {bad} WHERE push_token = ?");
            let changed = sqlx::query(&sql).bind(target(old).token().to_owned());
            assert_eq!(changed.execute(&db.pool).await.unwrap().rows_affected(), 1);
        }
        let sleepers = db.sleepers(&number("101")).await.unwrap();
        assert_eq!(sleepers.len(), 1);
        assert_eq!(sleepers[0].target, target('c'));
        // Nobody may wait for the two that cannot be woken.
        let stored = db.extensions().await.unwrap();
        let mut devices = stored.extensions[0].devices.iter();
        let woken = devices.clone().filter(|device| device.woken_by.is_some());
        assert_eq!(woken.count(), 1);
        assert!(devices.any(|d| d.username == sleepers[0].device && d.woken_by == Some("apns")));
        assert_eq!(stored.problems.len(), 2, "{:?}", stored.problems);
    }

    #[tokio::test]
    async fn a_dead_token_is_forgotten_but_never_a_newer_one() {
        let (_dir, db) = open().await;
        add(&db, "101").await.unwrap();
        let device = phone(&db, "101").await;
        let read = async || db.sleepers(&number("101")).await.unwrap().pop();

        // Another token arrived after this was read.
        db.set_push_target(&device, &target('a')).await.unwrap();
        let old = read().await.unwrap();
        db.set_push_target(&device, &target('b')).await.unwrap();
        assert!(!db.forget_push_target(&old, None).await.unwrap());
        assert_eq!(read().await.unwrap().target, target('b'));

        // The same token arrived again, so the phone says that it works.
        let old = read().await.unwrap();
        tokio::time::sleep(Duration::from_millis(2)).await;
        db.set_push_target(&device, &target('b')).await.unwrap();
        assert!(!db.forget_push_target(&old, None).await.unwrap());

        // It stopped working before the phone sent it.
        let now = read().await.unwrap();
        let before = SystemTime::now() - MINUTE;
        assert!(!db.forget_push_target(&now, Some(before)).await.unwrap());
        assert!(read().await.is_some());
        let after = SystemTime::now() + MINUTE;
        assert!(db.forget_push_target(&now, Some(after)).await.unwrap());
        assert_eq!(read().await, None);
        // The phone itself stays.
        db.set_push_target(&device, &target('c')).await.unwrap();
        let now = read().await.unwrap();
        assert!(db.forget_push_target(&now, None).await.unwrap());
        assert_eq!(read().await, None);
    }
}
