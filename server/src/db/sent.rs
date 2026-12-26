//! What this server and the engine have to agree on: which site is which.

use std::{collections::HashMap, time::SystemTime};

use ::types::limits::LAST_REVISION;
use sqlx::Row;

use super::{
    Action, Caller, Db, DbError, from_unix_seconds, mail::insert_engine_notice, text, unix_seconds,
};
use crate::{
    engine::{InUse, Told},
    mail::Letter,
    types::{DatabaseId, DeviceId, ExtensionNumber, MailAddress},
};

/// A phone that is not in the database any more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    pub device: DeviceId,
    /// Whose it was.
    pub extension: Option<ExtensionNumber>,
}

/// Whether an office was to lose its last route to emergency services. The engine refuses a site
/// that takes one away, because that is an accident most of the time, unless it hears that it is
/// meant.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RouteRemoved {
    #[default]
    Never,
    /// Somebody has asked for it, and no site has said so yet. Below 0, and another one each time:
    /// it can happen again while a site is being described that does not have it yet.
    AskedFor(i64),
    /// The first site without it had this revision.
    With(u64),
}

impl RouteRemoved {
    pub(super) fn from_stored(value: Option<i64>) -> Self {
        match value {
            None => Self::Never,
            Some(value) => u64::try_from(value).map_or(Self::AskedFor(value), Self::With),
        }
    }

    /// Whether an engine that uses the site with this revision has not heard of it yet. That holds
    /// also after a new start, and after the engine has gone back to an older site.
    pub fn is_new_for(self, revision: u64) -> bool {
        match self {
            Self::Never => false,
            Self::AskedFor(_) => true,
            Self::With(first) => revision < first,
        }
    }

    fn asked_for(self) -> Option<i64> {
        match self {
            Self::AskedFor(mark) => Some(mark),
            Self::Never | Self::With(_) => None,
        }
    }
}

/// Somebody has said that an office is to be without a route.
pub(super) const ROUTE_REMOVED: &str =
    "UPDATE site SET route_removed = min(ifnull(route_removed, 0), 0) - 1";

/// The engine can name very many phones, so this must be quick for each of them.
const REMOVED_AMONG: &str = "\
    SELECT value AS device, \
           (SELECT extension FROM audit WHERE device = value ORDER BY id DESC LIMIT 1) AS extension \
    FROM json_each(?) WHERE value NOT IN (SELECT username FROM devices) \
    AND value NOT IN (SELECT username FROM browsers)";

const NUMBERS_OF: &str = "\
    SELECT d.username, e.number FROM \
    (SELECT username, extension_id FROM devices \
     UNION ALL SELECT username, extension_id FROM browsers) d \
    JOIN extensions e ON e.id = d.extension_id \
    WHERE d.username IN (SELECT value FROM json_each(?))";

impl Db {
    /// The name of this database, which it keeps for ever.
    pub async fn name(&self) -> Result<DatabaseId, DbError> {
        let row = sqlx::query("SELECT database FROM site").fetch_one(&self.pool);
        let row = row.await?;
        DatabaseId::parse(text(&row, "database")?.unwrap_or_default())
            .map_err(|_| DbError::Corrupt("name of the database"))
    }

    /// The revision of the site with this content. It stays the same until there is something new,
    /// so the engine can say with it which site it means.
    ///
    /// The engine says which one it uses and which one it has set aside. After the database was
    /// restored from a backup, both can be higher than anything in it. A number that the engine
    /// knows never comes to mean another site.
    ///
    /// `removed` is what was known when this content was read.
    pub async fn revision_of(
        &self,
        content: &str,
        removed: RouteRemoved,
        in_use: u64,
        set_aside: Option<u64>,
    ) -> Result<u64, DbError> {
        let highest = in_use.max(set_aside.unwrap_or_default());
        let mut tx = self.begin().await?;
        let row = sqlx::query("SELECT revision, content FROM site");
        let row = row.fetch_one(&mut *tx).await?;
        let last = u64::try_from(row.try_get::<i64, _>("revision")?)
            .map_err(|_| DbError::Corrupt("revision"))?;
        let is_known = last > highest || last == in_use || Some(last) == set_aside;
        if is_known && text(&row, "content")? == Some(content) {
            // Nothing is written, so this works on a full disk.
            return Ok(last);
        }
        let now = u64::try_from(unix_seconds(SystemTime::now())).unwrap_or_default();
        let next = last.max(highest).saturating_add(1).max(now);
        if next > LAST_REVISION {
            return Err(DbError::LastRevision);
        }
        // Only what was asked for before this content was read is in it.
        sqlx::query(
            "UPDATE site SET revision = ?1, content = ?2, \
             route_removed = CASE WHEN route_removed = ?3 THEN ?1 ELSE route_removed END",
        )
        .bind(stored(next)?)
        .bind(content)
        .bind(removed.asked_for())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(next)
    }

    /// The engine gets a site now that lacks the password of a line, because nobody can read it. It is
    /// known here and not only in this process: the key is read when the server starts, so there is
    /// always a new start before it is back.
    pub async fn passwords_are_missing(&self) -> Result<(), DbError> {
        if !self.lacks_passwords().await? {
            sqlx::query("UPDATE site SET sent_without_password = 1")
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    /// Every password can be read. If the engine was sent a site without one, the next one is new,
    /// although it says the same: the engine may have none for that line.
    pub async fn passwords_are_there(&self) -> Result<(), DbError> {
        if self.lacks_passwords().await? {
            sqlx::query("UPDATE site SET content = NULL, sent_without_password = 0")
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    async fn lacks_passwords(&self) -> Result<bool, DbError> {
        let row = sqlx::query("SELECT sent_without_password FROM site").fetch_one(&self.pool);
        Ok(row.await?.try_get(0)?)
    }

    /// Whether this database has ever given this revision, or a later one.
    pub async fn has_given(&self, revision: u64) -> Result<bool, DbError> {
        let row = sqlx::query("SELECT revision >= ? FROM site").bind(stored(revision)?);
        Ok(row.fetch_one(&self.pool).await?.try_get(0)?)
    }

    /// The next site gets a higher revision than this one, which the engine knows from another
    /// copy of this database.
    pub async fn take_over(&self, revision: u64, is_older_copy: bool) -> Result<(), DbError> {
        let since = is_older_copy.then(|| unix_seconds(SystemTime::now()));
        sqlx::query(
            "UPDATE site SET revision = max(revision, ?1), content = NULL, \
             older_since = coalesce(older_since, ?2)",
        )
        .bind(stored(revision)?)
        .bind(since)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Since when an older copy is in use. Nothing that people can do on a page ends that, because
    /// whoever does it may have come back with the copy.
    pub async fn older_copy(&self) -> Result<Option<SystemTime>, DbError> {
        let row = sqlx::query("SELECT older_since FROM site").fetch_one(&self.pool);
        let since: Option<i64> = row.await?.try_get("older_since")?;
        Ok(since.map(from_unix_seconds))
    }

    /// Gives the site a new revision without a change, for an engine that has failed with it. It
    /// would not get the one from before again.
    pub async fn try_site_again(&self, by: &Caller) -> Result<(), DbError> {
        let mut tx = self.begin_for(by).await?;
        sqlx::query("UPDATE site SET content = NULL")
            .execute(&mut *tx)
            .await?;
        self.record_site(&mut tx, by, Action::TrySiteAgain).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Since when the engine uses this in the place of the site with this revision, and what was
    /// mailed about it. The first time is now.
    pub async fn set_aside(
        &self,
        revision: u64,
        in_use: InUse,
    ) -> Result<(SystemTime, Told), DbError> {
        let revision = stored(revision)?;
        let mut tx = self.begin().await?;
        let known =
            sqlx::query("SELECT since, told FROM set_aside WHERE revision = ? AND in_use = ?")
                .bind(revision)
                .bind(in_use.as_str())
                .fetch_optional(&mut *tx)
                .await?;
        if let Some(row) = known {
            let told = match row.try_get("told")? {
                0 => Told::Nothing,
                1 => Told::TheEvent,
                _ => Told::RemovedPhones,
            };
            return Ok((from_unix_seconds(row.try_get("since")?), told));
        }
        let now = unix_seconds(SystemTime::now());
        sqlx::query("REPLACE INTO set_aside (one, revision, in_use, since) VALUES (1, ?, ?, ?)")
            .bind(revision)
            .bind(in_use.as_str())
            .bind(now)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok((from_unix_seconds(now), Told::Nothing))
    }

    /// The engine has worked for a while with the site that it should have.
    pub async fn forget_set_aside(&self) -> Result<(), DbError> {
        sqlx::query("DELETE FROM set_aside")
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Puts the mail about it in line, once. If it says no, there is no room for it now.
    pub async fn tell_set_aside(
        &self,
        revision: u64,
        told: Told,
        to: &MailAddress,
        letter: &Letter,
    ) -> Result<bool, DbError> {
        let told = match told {
            Told::Nothing => 0,
            Told::TheEvent => 1,
            Told::RemovedPhones => 2,
        };
        let mut tx = self.begin().await?;
        if !insert_engine_notice(&mut tx, to, letter).await? {
            return Ok(false);
        }
        sqlx::query("UPDATE set_aside SET told = ? WHERE revision = ?")
            .bind(told)
            .bind(stored(revision)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Which of these phones were removed, and who had them, if the record still says so. With an
    /// older site, the engine can have let one in again.
    pub async fn removed_among(&self, phones: &[DeviceId]) -> Result<Vec<Removed>, DbError> {
        let ids: Vec<&str> = phones.iter().map(DeviceId::as_str).collect();
        let rows = sqlx::query(REMOVED_AMONG)
            .bind(serde_json::json!(ids).to_string())
            .fetch_all(&self.pool)
            .await?;
        let removed = rows.iter().filter_map(|row| {
            let device = text(row, "device").ok()??;
            let extension = text(row, "extension").ok()?;
            Some(Removed {
                device: DeviceId::parse(device).ok()?,
                extension: extension.and_then(|number| ExtensionNumber::parse(number).ok()),
            })
        });
        Ok(removed.collect())
    }

    /// Whose phones these are. One that is not in the database has no number.
    pub async fn numbers_of(
        &self,
        phones: &[DeviceId],
    ) -> Result<HashMap<DeviceId, ExtensionNumber>, DbError> {
        let ids: Vec<&str> = phones.iter().map(DeviceId::as_str).collect();
        let rows = sqlx::query(NUMBERS_OF)
            .bind(serde_json::json!(ids).to_string())
            .fetch_all(&self.pool)
            .await?;
        let numbers = rows.iter().filter_map(|row| {
            let device = text(row, "username").ok()??;
            let number = text(row, "number").ok()??;
            Some((
                DeviceId::parse(device).ok()?,
                ExtensionNumber::parse(number).ok()?,
            ))
        });
        Ok(numbers.collect())
    }
}

/// The engine can say any number.
fn stored(revision: u64) -> Result<i64, DbError> {
    i64::try_from(revision).map_err(|_| DbError::LastRevision)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::{
        db::{
            Patience,
            tests::{add, open},
            voicemail::tests::number,
        },
        types::new_device_id,
    };

    const NEVER: RouteRemoved = RouteRemoved::Never;

    #[tokio::test]
    async fn a_revision_always_means_the_same_site() {
        let (dir, db) = open().await;
        let of = async |db: &Db, content| db.revision_of(content, NEVER, 0, None).await.unwrap();
        let before = u64::try_from(unix_seconds(SystemTime::now())).unwrap();
        let first = of(&db, "a").await;
        // As high as the time, so that a database from a backup does not begin where it was.
        assert!(first >= before);
        assert_eq!(of(&db, "a").await, first);
        let second = of(&db, "b").await;
        assert!(second > first);
        // The engine has had another one in between.
        let third = of(&db, "a").await;
        assert!(third > second);
        // The engine has failed with it.
        db.try_site_again(&Caller::admin()).await.unwrap();
        let fourth = of(&db, "a").await;
        assert!(fourth > third);
        assert_eq!(of(&db, "a").await, fourth);

        // Also when the clock was wrong for a while.
        let far = "UPDATE site SET revision = 9000000000";
        sqlx::query(far).execute(&db.pool).await.unwrap();
        db.close().await;
        let db = Db::open(&dir.path().join("test.db")).await.unwrap();
        assert_eq!(of(&db, "a").await, 9_000_000_000);
        assert_eq!(of(&db, "c").await, 9_000_000_001);
    }

    /// An older database is back, and the engine has had newer sites since.
    #[tokio::test]
    async fn a_new_site_gets_no_number_that_the_engine_knows() {
        let (_dir, db) = open().await;
        let far = 9_000_000_000;
        let last = db.revision_of("a", NEVER, 0, None).await.unwrap();
        for (in_use, set_aside, expected) in [
            // Both sides mean the same one.
            (last, None, last),
            (last, Some(last - 1), last),
            (last - 1, Some(last), last),
            // The engine has never got this one.
            (last - 1, None, last),
            // The one that it knows is not from here, so it can be anything.
            (far, None, far + 1),
            (far + 1, Some(far + 5), far + 1),
            (far + 2, Some(far + 5), far + 6),
            (0, Some(far + 7), far + 8),
        ] {
            let revision = db.revision_of("a", NEVER, in_use, set_aside).await.unwrap();
            assert_eq!(revision, expected, "{in_use} {set_aside:?}");
        }
        for highest in [LAST_REVISION, u64::MAX] {
            let refused = db.revision_of("a", NEVER, highest, None).await;
            assert!(matches!(refused, Err(DbError::LastRevision)));
        }
        assert_eq!(db.revision_of("a", NEVER, 0, None).await.unwrap(), far + 8);
    }

    #[tokio::test]
    async fn an_older_copy_stays_one() {
        let (_dir, db) = open().await;
        let last = db.revision_of("a", NEVER, 0, None).await.unwrap();
        for known in [0, last - 1, last] {
            assert!(db.has_given(known).await.unwrap(), "{known}");
        }
        let newer = last + 1_000_000;
        assert!(!db.has_given(newer).await.unwrap());
        db.take_over(newer, false).await.unwrap();
        assert!(db.has_given(newer).await.unwrap());
        assert_eq!(db.older_copy().await.unwrap(), None);
        // Also if it is the same as before, because the engine knows that number as something else.
        assert_eq!(
            db.revision_of("a", NEVER, newer, None).await.unwrap(),
            newer + 1
        );

        db.take_over(newer + 100, true).await.unwrap();
        assert!(db.older_copy().await.unwrap().is_some());
        let long_ago = sqlx::query("UPDATE site SET older_since = 1000").execute(&db.pool);
        long_ago.await.unwrap();
        for (known, is_older_copy) in [(newer + 200, true), (newer + 300, false)] {
            db.take_over(known, is_older_copy).await.unwrap();
            assert_eq!(
                db.revision_of("a", NEVER, known, None).await.unwrap(),
                known + 1
            );
            let since = db.older_copy().await.unwrap();
            assert_eq!(since, Some(from_unix_seconds(1000)), "the first time");
        }
        // A number from another moment does not take anything back.
        db.take_over(newer, false).await.unwrap();
        assert!(db.has_given(newer + 301).await.unwrap());
    }

    /// Whatever the engine says.
    #[tokio::test]
    async fn there_are_few_mails_a_day_about_what_the_engine_says() {
        let (_dir, db) = open().await;
        let letter = |subject: &str| Letter {
            subject: subject.into(),
            text: "Text".into(),
            recording: None,
        };
        let to = MailAddress::parse("sam@office.example").unwrap();
        let sql = async |statement| {
            let done = sqlx::raw_sql(statement).execute(&db.pool);
            done.await.unwrap();
        };
        let subjects = async || {
            let rows = sqlx::query("SELECT subject FROM mail_notices ORDER BY id");
            let rows = rows.fetch_all(&db.pool).await.unwrap();
            let subjects = rows.iter().map(|row| row.get::<String, _>("subject"));
            subjects.collect::<Vec<_>>()
        };
        for _ in 0..2 {
            for n in 0..20 {
                let (nothing, event) = (Told::Nothing, Told::TheEvent);
                let (_, told) = db.set_aside(n, InUse::Previous).await.unwrap();
                assert_eq!(told, nothing);
                let letter = letter("Set aside");
                let is_told = db.tell_set_aside(n, event, &to, &letter).await.unwrap();
                assert_eq!(is_told, n < 5, "{n}");
                let (_, told) = db.set_aside(n, InUse::Previous).await.unwrap();
                assert_eq!(told, if is_told { event } else { nothing }, "{n}");
            }
            assert_eq!(subjects().await, ["Set aside"; 5]);
            // The mails have gone out, and a day goes by.
            sql("DELETE FROM mail_notices; UPDATE engine_mails SET at = at - 86401").await;
        }
    }

    #[tokio::test]
    async fn what_the_engine_says_takes_the_place_of_no_other_warning() {
        let (_dir, db) = open().await;
        let to = MailAddress::parse("sam@office.example").unwrap();
        let letter = || Letter {
            subject: "News".into(),
            text: "Text".into(),
            recording: None,
        };
        let many = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 500) \
                    INSERT INTO mail_notices (address, subject, text, created_at) \
                    SELECT 'sam@office.example', 'A password', 'Text', unixepoch() FROM n";
        sqlx::query(many).execute(&db.pool).await.unwrap();
        let others = async || {
            let row = sqlx::query("SELECT count(*) FROM mail_notices WHERE subject = 'A password'");
            let row = row.fetch_one(&db.pool).await.unwrap();
            row.get::<i64, _>(0)
        };
        let event = Told::TheEvent;
        let tell = async || db.tell_set_aside(5, event, &to, &letter()).await.unwrap();
        db.set_aside(5, InUse::Previous).await.unwrap();
        assert!(!tell().await);
        assert_eq!(others().await, 500);

        let one = "DELETE FROM mail_notices WHERE id = (SELECT max(id) FROM mail_notices)";
        sqlx::query(one).execute(&db.pool).await.unwrap();
        assert!(tell().await);
        assert_eq!(others().await, 499);
    }

    #[tokio::test]
    async fn a_database_keeps_its_name() {
        let (dir, db) = open().await;
        let name = db.name().await.unwrap();
        db.close().await;
        let db = Db::open(&dir.path().join("test.db")).await.unwrap();
        assert_eq!(db.name().await.unwrap(), name);
        let (_other, other) = open().await;
        assert_ne!(other.name().await.unwrap(), name);
    }

    #[tokio::test]
    async fn a_site_is_set_aside_since_the_first_time() {
        let (dir, db) = open().await;
        let (previous, nothing) = (InUse::Previous, InUse::EmergencyOnly);
        let (_, told) = db.set_aside(5, previous).await.unwrap();
        assert_eq!(told, Told::Nothing);
        sqlx::query("UPDATE set_aside SET since = 1000")
            .execute(&db.pool)
            .await
            .unwrap();
        let letter = Letter {
            subject: "News".into(),
            text: "Text".into(),
            recording: None,
        };
        let to = MailAddress::parse("sam@office.example").unwrap();
        let event = Told::TheEvent;
        db.tell_set_aside(5, event, &to, &letter).await.unwrap();
        db.close().await;

        let db = Db::open(&dir.path().join("test.db")).await.unwrap();
        let patience = Patience {
            tries: 1,
            timeouts: 1,
            longest_wait: Duration::from_secs(60),
        };
        let due = db.due_notices(SystemTime::now(), patience).await.unwrap();
        assert_eq!((due.len(), &*due[0].subject), (1, "News"));
        let since = from_unix_seconds(1000);
        assert_eq!(db.set_aside(5, previous).await.unwrap(), (since, event));
        let phones = Told::RemovedPhones;
        db.tell_set_aside(5, phones, &to, &letter).await.unwrap();
        assert_eq!(db.set_aside(5, previous).await.unwrap(), (since, phones));
        // It has become worse, and then someone has tried it again.
        for (revision, in_use) in [(5, nothing), (6, nothing)] {
            let (since, told) = db.set_aside(revision, in_use).await.unwrap();
            assert!(since > from_unix_seconds(1000), "{revision}");
            assert_eq!(told, Told::Nothing, "{revision}");
        }
        db.tell_set_aside(6, event, &to, &letter).await.unwrap();
        db.forget_set_aside().await.unwrap();
        let (_, told) = db.set_aside(6, nothing).await.unwrap();
        assert_eq!(told, Told::Nothing, "it has worked in between");
    }

    #[tokio::test]
    async fn a_removed_phone_is_known_by_whoever_had_it() {
        let (_dir, db) = open().await;
        let phone = add(&db, "101").await.unwrap();
        let removed = add(&db, "102").await.unwrap();
        db.delete_device(&Caller::admin(), &removed).await.unwrap();
        let stranger = new_device_id();
        let among = [phone.clone(), removed.clone(), stranger.clone()];
        let expected = [
            Removed {
                device: removed,
                extension: Some(number("102")),
            },
            Removed {
                device: stranger,
                extension: None,
            },
        ];
        assert_eq!(db.removed_among(&among).await.unwrap(), expected);
        assert_eq!(db.removed_among(&[]).await.unwrap(), []);
        let numbers = db.numbers_of(&among).await.unwrap();
        assert_eq!(numbers, HashMap::from([(phone, number("101"))]));
    }

    /// While this goes on, nothing else can use the database.
    #[tokio::test]
    async fn the_record_is_not_read_through_for_each_phone() {
        let (_dir, db) = open().await;
        let plan = format!("EXPLAIN QUERY PLAN {REMOVED_AMONG}");
        let plan = sqlx::query(&plan).bind("[]").fetch_all(&db.pool);
        let steps: Vec<String> = plan
            .await
            .unwrap()
            .iter()
            .map(|r| r.get("detail"))
            .collect();
        assert!(
            steps.iter().any(|step| step.contains("audit_by_device")),
            "{steps:?}"
        );
        let reads_all = |step: &String| step.starts_with("SCAN audit");
        assert!(!steps.iter().any(reads_all), "{steps:?}");
    }
}
