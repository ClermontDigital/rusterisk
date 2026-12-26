//! Pages in a browser that are phones, and where such pages can be from.
//!
//! A page has no password. Each of its connections to the engine is opened with a ticket, which the
//! server of the page asks this server for. So all that is stored of it is that there is one.

use std::time::SystemTime;

use ::types::{Origin, limits::ORIGINS};
use link::Broken;
use sqlx::{Row, SqliteConnection};

use super::{
    Action, Caller, Db, DbError, Device, Stored, Taken, already_exists,
    changes::{Changed, What},
    extension_id_from, found, from_unix_seconds, has_room,
    lines::Given,
    problem, shown, text, unix_seconds,
};
use crate::types::{DeviceId, DeviceKind, ExtensionNumber};

/// Where pages that can be phones are from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageAddress {
    pub origin: Origin,
    pub created_at: SystemTime,
}

/// Puts each page with the phones of its extension, as the last of them. One whose extension was
/// left out goes with it.
pub(super) async fn read_browsers(
    connection: &mut SqliteConnection,
    stored: &mut Stored,
) -> Result<(), DbError> {
    let rows = sqlx::query("SELECT extension_id, username, created_at FROM browsers")
        .fetch_all(connection)
        .await?;
    for row in &rows {
        stored.has_phones = true;
        let stored_username = text(row, "username")?.unwrap_or_default();
        let Ok(username) = DeviceId::parse(stored_username) else {
            let row = format!("device {}", shown(stored_username));
            let rule = "Left out: its username is not valid.";
            stored.problems.push(problem(row, rule));
            continue;
        };
        let owner = extension_id_from(row, "extension_id")?;
        let mut extensions = stored.extensions.iter_mut();
        if let Some(extension) = extensions.find(|it| owner.as_ref() == Some(&it.id)) {
            extension.devices.push(Device {
                username,
                kind: DeviceKind::Browser,
                name: None,
                platform: None,
                digest: None,
                connection_key: None,
                woken_by: None,
                office: None,
                created_at: from_unix_seconds(row.try_get("created_at")?),
            });
        }
    }
    Ok(())
}

/// In the order in which they were added.
pub(super) async fn read_origins(
    connection: &mut SqliteConnection,
    problems: &mut Vec<Broken>,
) -> Result<Vec<PageAddress>, DbError> {
    let rows = sqlx::query("SELECT origin, created_at FROM origins ORDER BY created_at, origin")
        .fetch_all(connection)
        .await?;
    let mut origins = Vec::with_capacity(rows.len());
    for row in &rows {
        let stored = text(row, "origin")?.unwrap_or_default();
        match Origin::parse(stored) {
            Ok(origin) => origins.push(PageAddress {
                origin,
                created_at: from_unix_seconds(row.try_get("created_at")?),
            }),
            Err(_) => {
                let shown: String = stored.chars().take(80).collect();
                let row = format!("address of pages {shown:?}");
                problems.push(problem(row, "Left out: it is not valid."));
            }
        }
    }
    Ok(origins)
}

/// Lets the person of this extension call with a page in a browser. Whoever has one already keeps
/// it, and nothing is new then.
pub(super) async fn allow_browser(
    connection: &mut SqliteConnection,
    given: &Given<'_>,
    extension_id: &str,
    username: &DeviceId,
) -> Result<bool, DbError> {
    let has_one = sqlx::query("SELECT 1 FROM browsers WHERE extension_id = ?")
        .bind(extension_id)
        .fetch_optional(&mut *connection)
        .await?;
    if has_one.is_some() {
        return Ok(false);
    }
    has_room(connection, extension_id).await?;
    sqlx::query("INSERT INTO browsers (extension_id, username, created_at) VALUES (?, ?, ?)")
        .bind(extension_id)
        .bind(username.as_str())
        .bind(unix_seconds(given.now))
        .execute(connection)
        .await?;
    Ok(true)
}

/// Lets pages from there be phones.
pub(super) async fn add_origin(
    connection: &mut SqliteConnection,
    given: &Given<'_>,
    origin: &Origin,
) -> Result<Changed, DbError> {
    // Those that are not valid count as well.
    let row = sqlx::query("SELECT count(*) AS origins FROM origins")
        .fetch_one(&mut *connection)
        .await?;
    let origins = usize::try_from(row.try_get::<i64, _>("origins")?).unwrap_or(usize::MAX);
    if origins >= ORIGINS {
        return Err(DbError::TooManyOrigins);
    }
    let added = sqlx::query("INSERT INTO origins (origin, created_at) VALUES (?, ?)")
        .bind(origin.as_str())
        .bind(unix_seconds(given.now))
        .execute(connection)
        .await;
    added.map_err(|error| match already_exists(error) {
        DbError::AlreadyExists => DbError::Taken(Taken::Origin),
        other => other,
    })?;
    let mut changed = Changed::of(Action::AddOrigin);
    changed.note(What::PageAddress, None, Some(origin.to_string()));
    Ok(changed)
}

/// No page from there can open a connection any more. Those that are open stay until they end.
pub(super) async fn remove_origin(
    connection: &mut SqliteConnection,
    origin: &Origin,
) -> Result<Changed, DbError> {
    let result = sqlx::query("DELETE FROM origins WHERE origin = ?")
        .bind(origin.as_str())
        .execute(connection)
        .await?;
    found(result.rows_affected())?;
    let mut changed = Changed::of(Action::RemoveOrigin);
    changed.note(What::PageAddress, Some(origin.to_string()), None);
    Ok(changed)
}

impl Db {
    /// Where pages that can be phones are from, in the order in which they were added.
    pub async fn origins(&self) -> Result<Vec<PageAddress>, DbError> {
        let mut connection = self.pool.acquire().await?;
        read_origins(&mut *connection, &mut Vec::new()).await
    }

    /// Takes the page in a browser away from this extension. The engine closes its connection and
    /// ends its calls with the next site. Says whether there was one. The connection of another
    /// system finds only its own extensions.
    pub async fn end_browser(
        &self,
        by: &Caller,
        number: &ExtensionNumber,
    ) -> Result<bool, DbError> {
        let mut change = self.begin_site_change(by).await?;
        let tx = &mut change.tx;
        let extension = sqlx::query("SELECT id, connection FROM extensions WHERE number = ?")
            .bind(number.as_str())
            .fetch_optional(&mut **tx)
            .await?
            .ok_or(DbError::NotFound)?;
        // For the connection of another system, there are only its own.
        let owner: Option<i64> = extension.try_get("connection")?;
        let own = by.who.connection();
        if own.is_some_and(|own| owner != Some(i64::from(own.0))) {
            return Err(DbError::NotFound);
        }
        let id: &[u8] = extension.try_get("id")?;
        let removed = sqlx::query(
            "DELETE FROM browsers WHERE extension_id = CAST(? AS TEXT) RETURNING username",
        )
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?;
        let Some(removed) = removed else {
            return Ok(false);
        };
        let username = text(&removed, "username")?.and_then(|it| DeviceId::parse(it).ok());
        let action = Action::EndBrowser;
        self.record(tx, by, action, number.as_str(), username.as_ref())
            .await?;
        change.commit().await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::open;

    #[tokio::test]
    async fn what_is_not_valid_is_left_out_and_named() {
        let (_dir, db) = open().await;
        let id = "0123456789abcdef0123456789abcdef";
        let rows = format!(
            "INSERT INTO extensions (id, number, name, created_at) \
              VALUES ('{id}', '101', 'Reception', 0); \
             INSERT INTO browsers VALUES ('{id}', 'no name', 0); \
             INSERT INTO origins VALUES ('http://office.example', 0), ('https://office.example', 1)"
        );
        sqlx::raw_sql(&rows).execute(&db.pool).await.unwrap();
        let stored = db.stored().await.unwrap();
        // It counts as a phone all the same, so that the engine is not told of an empty site.
        assert!(stored.has_phones);
        assert!(stored.extensions[0].devices.is_empty());
        let origins = stored.origins.iter().map(|it| it.origin.as_str());
        assert_eq!(origins.collect::<Vec<_>>(), ["https://office.example"]);
        let named = stored.problems.iter().map(|it| &*it.row);
        let expected = [
            "device \"no name\"",
            "address of pages \"http://office.example\"",
        ];
        assert_eq!(named.collect::<Vec<_>>(), expected);
    }
}
