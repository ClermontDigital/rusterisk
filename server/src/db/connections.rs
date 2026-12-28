//! Other systems with users of their own, whose servers talk to this API with a secret.
//!
//! A connection acts only on its own extensions: those that it has made in its range of numbers,
//! and those that an administrator has handed to it. For every other one it finds nothing.

use std::time::{Duration, SystemTime};

use ::types::Net;
use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};

use super::{
    Action, Caller, Db, DbError, Taken, Who, already_exists,
    changes::{Changed, Made, What},
    found, from_unix_seconds,
    lines::Given,
    mail::add_notice_of_system,
    text, unix_seconds,
};
use crate::{
    random,
    types::{DeviceId, DisplayName, ExtensionNumber, SecretHash, new_device_id},
};

/// So many can be there.
pub const CONNECTIONS: usize = 20;
/// So many networks can one of them name.
pub const NETWORKS_PER_CONNECTION: usize = 5;
/// A secret goes on working for so long after a new one, unless somebody says that it was stolen.
/// That is the time to bring the new one to the other system.
pub const OLD_SECRET_WORKS: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ConnectionId(pub u32);

/// How every secret of a connection begins. Tools that look for secrets in the wrong places know
/// it by that, and so does this server before it looks one up.
pub const SECRET_MARK: &str = "rsk_";

/// What another system proves itself with. 256 bits behind the mark. It is shown once, and only
/// its hash is kept.
#[derive(Clone)]
pub struct ConnectionSecret(String);

impl ConnectionSecret {
    pub fn generate() -> Self {
        Self(format!("{SECRET_MARK}{}", random::hex::<32>()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn hash(&self) -> SecretHash {
        SecretHash::of(&self.0)
    }
}

impl std::fmt::Debug for ConnectionSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ConnectionSecret(hidden)")
    }
}

/// What a connection may do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rights {
    /// Read calls, and how lines and numbers are.
    pub calls: bool,
    /// List, add and change its extensions, and let them call in a browser.
    pub people: bool,
    /// The apps and browsers that it brings in may hear the voicemail of their extension.
    pub messages: bool,
}

impl Rights {
    /// At least one, each of them once, and `messages` only together with `people`.
    pub fn named<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<Self> {
        let mut rights = Self::default();
        for name in names {
            let right = match name {
                "calls" => &mut rights.calls,
                "people" => &mut rights.people,
                "messages" => &mut rights.messages,
                _ => return None,
            };
            if std::mem::replace(right, true) {
                return None;
            }
        }
        let is_any = rights.calls || rights.people;
        (is_any && (rights.people || !rights.messages)).then_some(rights)
    }

    pub fn names(self) -> Vec<&'static str> {
        let all = [
            (self.calls, "calls"),
            (self.people, "people"),
            (self.messages, "messages"),
        ];
        let has = all.into_iter().filter(|(has, _)| *has);
        has.map(|(_, name)| name).collect()
    }
}

/// The extension numbers that a connection can give to its people, both ends included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumberRange {
    first: ExtensionNumber,
    last: ExtensionNumber,
}

impl NumberRange {
    /// Both have as many digits, so that nobody has to ask whether 20 is between 100 and 300.
    pub fn new(first: ExtensionNumber, last: ExtensionNumber) -> Option<Self> {
        let is_range =
            first.as_str().len() == last.as_str().len() && first.as_str() <= last.as_str();
        is_range.then_some(Self { first, last })
    }

    pub fn first(&self) -> &ExtensionNumber {
        &self.first
    }

    pub fn last(&self) -> &ExtensionNumber {
        &self.last
    }

    pub fn has(&self, number: &ExtensionNumber) -> bool {
        let (first, last, number) = (self.first.as_str(), self.last.as_str(), number.as_str());
        number.len() == first.len() && first <= number && number <= last
    }

    fn in_words(&self) -> String {
        format!("{} to {}", self.first, self.last)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    pub id: ConnectionId,
    pub name: DisplayName,
    pub rights: Rights,
    pub range: Option<NumberRange>,
    /// Where its requests come from. Empty: from anywhere.
    pub networks: Vec<Net>,
    /// Without one it does not work, and somebody has to make a new one.
    pub has_secret: bool,
    pub created_at: SystemTime,
    /// To the minute.
    pub last_used_at: Option<SystemTime>,
    /// How many extensions are its own.
    pub extensions: u32,
}

/// One as somebody asks for it.
#[derive(Debug, Clone)]
pub struct NewConnection {
    pub name: DisplayName,
    pub rights: Rights,
    pub range: Option<NumberRange>,
    pub networks: Vec<Net>,
    /// Of the secret, which only the other system has.
    pub secret: SecretHash,
}

/// The connection that is asking, as the record knows it.
#[derive(Debug, Clone)]
pub struct Asking {
    pub id: ConnectionId,
    pub name: DisplayName,
    /// What it came with. Every change looks it up again.
    pub secret: SecretHash,
    /// Whether it has the right `messages`.
    pub hears_messages: bool,
}

impl PartialEq for Asking {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.name == other.name && self.secret.matches(&other.secret)
    }
}

impl Eq for Asking {}

macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT c.id, c.name, c.rights, c.first_number, c.last_number, c.networks, \
             c.created_at, c.last_used_at, c.secret_hash IS NOT NULL AS has_secret, \
             (SELECT count(*) FROM extensions e WHERE e.connection = c.id) AS extensions \
             FROM connections c ",
            $rest
        )
    };
}

/// `None` when what is stored is not valid. Such a one lets nobody in.
fn connection_from(row: &SqliteRow) -> Result<Option<Connection>, DbError> {
    let number = |column| -> Result<Option<ExtensionNumber>, DbError> {
        Ok(text(row, column)?.and_then(|number| ExtensionNumber::parse(number).ok()))
    };
    let stored_range = (text(row, "first_number")?, text(row, "last_number")?);
    let range = match (number("first_number")?, number("last_number")?) {
        (Some(first), Some(last)) => NumberRange::new(first, last),
        _ => None,
    };
    let networks = text(row, "networks")?.unwrap_or_default();
    let networks: Result<Vec<Net>, _> = networks.split_ascii_whitespace().map(str::parse).collect();
    let rights = text(row, "rights")?.unwrap_or_default();
    let name = DisplayName::parse(text(row, "name")?.unwrap_or_default());
    let id = u32::try_from(row.try_get::<i64, _>("id")?);
    let last_used_at: Option<i64> = row.try_get("last_used_at")?;
    let extensions: i64 = row.try_get("extensions")?;
    let (Ok(id), Ok(name), Ok(networks), Some(rights)) = (
        id,
        name,
        networks,
        Rights::named(rights.split_ascii_whitespace()),
    ) else {
        return Ok(None);
    };
    if range.is_none() && stored_range != (None, None) {
        return Ok(None);
    }
    Ok(Some(Connection {
        id: ConnectionId(id),
        name,
        rights,
        range,
        networks,
        has_secret: row.try_get::<i64, _>("has_secret")? != 0,
        created_at: from_unix_seconds(row.try_get("created_at")?),
        last_used_at: last_used_at.map(from_unix_seconds),
        extensions: u32::try_from(extensions).unwrap_or(u32::MAX),
    }))
}

async fn read_connections(connection: &mut SqliteConnection) -> Result<Vec<Connection>, DbError> {
    let rows = sqlx::query(select!("ORDER BY c.id"));
    let rows = rows.fetch_all(connection).await?;
    let connections = rows.iter().map(connection_from);
    let connections: Result<Vec<_>, _> = connections.collect();
    Ok(connections?.into_iter().flatten().collect())
}

/// Whether the connection that asks is still what it was when it was let in.
pub(super) async fn still_works(
    connection: &mut SqliteConnection,
    asking: &Asking,
    now: SystemTime,
) -> Result<bool, DbError> {
    let row = sqlx::query(
        "SELECT 1 FROM connections c WHERE c.id = ?3 AND (c.secret_hash = ?1 \
         OR (c.old_secret_hash = ?1 AND c.old_secret_until > ?2))",
    )
    .bind(asking.secret.to_hex())
    .bind(unix_seconds(now))
    .bind(asking.id.0)
    .fetch_optional(connection)
    .await?;
    Ok(row.is_some())
}

/// Whether this connection can give this number to one of its people.
pub(super) async fn may_give(
    connection: &mut SqliteConnection,
    id: ConnectionId,
    number: &ExtensionNumber,
) -> Result<(), DbError> {
    let row = sqlx::query("SELECT first_number, last_number FROM connections WHERE id = ?")
        .bind(id.0)
        .fetch_optional(connection)
        .await?
        .ok_or(DbError::NotLetIn)?;
    let end = |column| -> Result<Option<ExtensionNumber>, DbError> {
        Ok(text(&row, column)?.and_then(|number| ExtensionNumber::parse(number).ok()))
    };
    let range = match (end("first_number")?, end("last_number")?) {
        (Some(first), Some(last)) => NumberRange::new(first, last),
        _ => None,
    };
    if range.is_some_and(|range| range.has(number)) {
        Ok(())
    } else {
        Err(DbError::NotInRange)
    }
}

fn networks_as_text(networks: &[Net]) -> String {
    let networks: Vec<_> = networks.iter().map(Net::to_string).collect();
    networks.join(" ")
}

fn in_words(connection: &NewConnection, changed: &mut Changed) {
    let rights = connection.rights.names().join(", ");
    changed.note(What::Rights, None, Some(rights));
    let range = connection.range.as_ref().map(NumberRange::in_words);
    changed.note(What::NumberRange, None, range);
    let networks = &connection.networks;
    let networks = (!networks.is_empty()).then(|| networks_as_text(networks));
    changed.note(What::ComesFrom, None, networks);
}

/// Adds one. From now on whoever has its secret can do what its rights say.
pub(super) async fn add_connection(
    connection: &mut SqliteConnection,
    given: &Given<'_>,
    new: &NewConnection,
) -> Result<Changed, DbError> {
    // Those that are not valid count as well.
    let row = sqlx::query("SELECT count(*) FROM connections");
    let count: i64 = row.fetch_one(&mut *connection).await?.try_get(0)?;
    if usize::try_from(count).unwrap_or(usize::MAX) >= CONNECTIONS {
        return Err(DbError::TooManyConnections);
    }
    let range = new.range.as_ref();
    let added = sqlx::query(
        "INSERT INTO connections \
         (name, rights, first_number, last_number, secret_hash, networks, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(new.name.as_str())
    .bind(new.rights.names().join(" "))
    .bind(range.map(|range| range.first.as_str()))
    .bind(range.map(|range| range.last.as_str()))
    .bind(new.secret.to_hex())
    .bind(networks_as_text(&new.networks))
    .bind(unix_seconds(given.now))
    .fetch_one(connection)
    .await;
    let added = added.map_err(|error| match already_exists(error) {
        DbError::AlreadyExists => DbError::Taken(Taken::ConnectionName),
        other => other,
    })?;
    let id = u32::try_from(added.try_get::<i64, _>("id")?);
    let id = ConnectionId(id.map_err(|_| DbError::Corrupt("ID of a connection"))?);
    let mut changed = Changed::of(Action::AddConnection);
    changed.note(What::Connection, None, Some(new.name.to_string()));
    in_words(new, &mut changed);
    changed.made = Some(Made::Connection(id));
    Ok(changed)
}

/// Gives it another secret. The one before goes on working for a day, so that there is time to
/// bring the new one to the other system. If it was stolen, it ends at once, and so does every
/// connection of a page that came in with it.
pub(super) async fn new_secret(
    connection: &mut SqliteConnection,
    given: &Given<'_>,
    id: ConnectionId,
    secret: &SecretHash,
    stolen: bool,
) -> Result<Changed, DbError> {
    let name = name_of(connection, id).await?;
    let until = (!stolen).then(|| unix_seconds(given.now + OLD_SECRET_WORKS));
    // Without one before there is none to keep.
    let result = sqlx::query(
        "UPDATE connections SET \
         old_secret_hash = CASE WHEN ?2 IS NULL THEN NULL ELSE secret_hash END, \
         old_secret_until = CASE WHEN secret_hash IS NULL THEN NULL ELSE ?2 END, \
         secret_hash = ?1 WHERE id = ?3",
    )
    .bind(secret.to_hex())
    .bind(until)
    .bind(id.0)
    .execute(&mut *connection)
    .await;
    // Two connections with one secret would be one.
    let result = result.map_err(|error| match already_exists(error) {
        DbError::AlreadyExists => DbError::Corrupt("secret of a connection"),
        other => other,
    })?;
    found(result.rows_affected())?;
    let mut changed = Changed::of(Action::NewConnectionSecret);
    changed.note(What::Connection, None, Some(name));
    let before = if stolen {
        new_pages(connection, id).await?;
        "ended at once"
    } else {
        "works for 24 hours more"
    };
    changed.note(What::OldSecret, None, Some(before.into()));
    Ok(changed)
}

/// Each page of its extensions becomes another device, so that every one of them has to come back
/// with a new ticket.
async fn new_pages(connection: &mut SqliteConnection, id: ConnectionId) -> Result<(), DbError> {
    let rows = sqlx::query(
        "SELECT b.extension_id FROM browsers b JOIN extensions e ON e.id = b.extension_id \
         WHERE e.connection = ?",
    )
    .bind(id.0)
    .fetch_all(&mut *connection)
    .await?;
    for row in &rows {
        let extension: &[u8] = row.try_get("extension_id")?;
        sqlx::query("UPDATE browsers SET username = ? WHERE extension_id = CAST(? AS TEXT)")
            .bind(new_device_id().as_str())
            .bind(extension)
            .execute(&mut *connection)
            .await?;
    }
    Ok(())
}

/// The pages of its extensions go, or the page of one of them.
async fn end_pages(
    connection: &mut SqliteConnection,
    id: ConnectionId,
    only: Option<&str>,
) -> Result<(), DbError> {
    sqlx::query(
        "DELETE FROM browsers WHERE extension_id IN \
         (SELECT id FROM extensions WHERE connection = ?1 AND (?2 IS NULL OR id = ?2))",
    )
    .bind(id.0)
    .bind(only)
    .execute(connection)
    .await?;
    Ok(())
}

async fn name_of(connection: &mut SqliteConnection, id: ConnectionId) -> Result<String, DbError> {
    Ok(name_and_rights_of(connection, id).await?.0)
}

async fn name_and_rights_of(
    connection: &mut SqliteConnection,
    id: ConnectionId,
) -> Result<(String, Rights), DbError> {
    let row = sqlx::query("SELECT name, rights FROM connections WHERE id = ?")
        .bind(id.0)
        .fetch_optional(connection)
        .await?
        .ok_or(DbError::NotFound)?;
    let name = String::from_utf8_lossy(row.try_get("name")?).into_owned();
    let rights = text(&row, "rights")?.unwrap_or_default();
    // One whose rights nobody can read has none.
    let rights = Rights::named(rights.split_ascii_whitespace()).unwrap_or_default();
    Ok((name, rights))
}

/// Hands an extension over to a connection, or takes it back. The page in a browser goes with
/// that if it belonged to another connection before, which may have brought it in.
pub(super) async fn hand_over(
    connection: &mut SqliteConnection,
    number: &ExtensionNumber,
    to: Option<ConnectionId>,
) -> Result<Changed, DbError> {
    let row = sqlx::query(
        "SELECT e.id, e.number, e.name, e.connection, e.mail_to, e.mail_confirmed, \
         c.name AS owner FROM extensions e \
         LEFT JOIN connections c ON c.id = e.connection WHERE e.number = ?",
    )
    .bind(number.as_str())
    .fetch_optional(&mut *connection)
    .await?
    .ok_or(DbError::NotFound)?;
    let extension: String = row.try_get("id")?;
    let name = String::from_utf8_lossy(row.try_get("name")?).into_owned();
    let before: Option<i64> = row.try_get("connection")?;
    let before = before
        .and_then(|id| u32::try_from(id).ok())
        .map(ConnectionId);
    let owner: Option<&[u8]> = row.try_get("owner")?;
    let owner = owner.map(|name| String::from_utf8_lossy(name).into_owned());
    let new_owner = match to {
        Some(id) => Some(name_and_rights_of(connection, id).await?),
        None => None,
    };
    let mut changed = Changed::of(Action::HandOver);
    changed.extension = Some((number.to_string(), name));
    if before == to {
        // Nothing to confirm, and nothing to record.
        changed.needs_confirmation = false;
        changed.is_the_same = true;
        return Ok(changed);
    }
    if let Some(before) = before {
        end_pages(connection, before, Some(&extension)).await?;
    }
    sqlx::query("UPDATE extensions SET connection = ? WHERE id = ?")
        .bind(to.map(|id| id.0))
        .bind(&extension)
        .execute(&mut *connection)
        .await?;
    // Whoever confirms this and whoever reads the record see what else goes with it, and so does
    // the person, if the mail about messages goes to an address of their own.
    let new_owner = match new_owner {
        Some((system, rights)) if rights.messages => {
            if let Ok(system) = DisplayName::parse(&system) {
                add_notice_of_system(connection, &row, &system).await?;
            }
            Some(format!("{system}, where its messages can be heard"))
        }
        Some((system, _)) => Some(system),
        None => None,
    };
    changed.note(What::Connection, owner, new_owner);
    // Whoever has its secret can let this person call from then on.
    changed.needs_confirmation = to.is_some();
    Ok(changed)
}

impl Given<'_> {
    /// Whether whoever asks may act on an extension with this owner. A connection may only on its
    /// own, and everybody else on all.
    pub(super) fn may_touch(&self, owner: Option<i64>) -> bool {
        self.connection
            .is_none_or(|own| owner == Some(i64::from(own.0)))
    }
}

impl Who {
    /// The connection that asks, if one does.
    pub fn connection(&self) -> Option<ConnectionId> {
        match self {
            Self::Connection(asking) => Some(asking.id),
            _ => None,
        }
    }

    /// Whether a connection asks that may hear the messages of its extensions.
    pub fn hears_messages(&self) -> bool {
        matches!(self, Self::Connection(asking) if asking.hears_messages)
    }
}

impl Db {
    /// Those that are valid, in the order in which they were added.
    pub async fn connections(&self) -> Result<Vec<Connection>, DbError> {
        read_connections(&mut *self.pool.acquire().await?).await
    }

    /// Whose secret this is. The database compares hashes, so timing says nothing useful about a
    /// secret.
    pub async fn connection_with_secret(
        &self,
        secret: &SecretHash,
        now: SystemTime,
    ) -> Result<Option<Connection>, DbError> {
        let row = sqlx::query(select!(
            "WHERE c.secret_hash = ?1 OR (c.old_secret_hash = ?1 AND c.old_secret_until > ?2)"
        ))
        .bind(secret.to_hex())
        .bind(unix_seconds(now))
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.as_ref().map(connection_from).transpose()?.flatten())
    }

    /// Writes down that it was used. Nobody waits for this.
    pub async fn connection_used(&self, id: ConnectionId, now: SystemTime) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        sqlx::query("UPDATE connections SET last_used_at = ? WHERE id = ?")
            .bind(unix_seconds(now))
            .bind(id.0)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Takes a connection back. Its secret is gone, and so are the pages in browsers of its
    /// extensions. The extensions stay, with their phones, and belong to nobody. Nobody has to
    /// confirm this, because it only takes away.
    pub async fn remove_connection(&self, by: &Caller, id: ConnectionId) -> Result<(), DbError> {
        let mut change = self.begin_site_change(by).await?;
        let tx = &mut change.tx;
        let name = name_of(tx, id).await?;
        end_pages(tx, id, None).await?;
        sqlx::query("UPDATE extensions SET connection = NULL WHERE connection = ?")
            .bind(id.0)
            .execute(&mut **tx)
            .await?;
        sqlx::query("DELETE FROM connections WHERE id = ?")
            .bind(id.0)
            .execute(&mut **tx)
            .await?;
        let mut changed = Changed::of(Action::RemoveConnection);
        changed.note(What::Connection, Some(name), None);
        changed.needs_confirmation = false;
        self.record_changed(tx, by, &changed).await?;
        change.commit().await
    }

    /// The page in a browser of this extension, and the name of its person. For a connection there
    /// are only its own extensions.
    pub async fn page_of(
        &self,
        by: &Caller,
        number: &ExtensionNumber,
    ) -> Result<(DeviceId, DisplayName), DbError> {
        let row = sqlx::query(
            "SELECT e.name, e.connection, b.username FROM extensions e \
             LEFT JOIN browsers b ON b.extension_id = e.id WHERE e.number = ?",
        )
        .bind(number.as_str())
        .fetch_optional(&self.pool)
        .await?
        .ok_or(DbError::NotFound)?;
        let owner: Option<i64> = row.try_get("connection")?;
        let own = by.who.connection();
        if own.is_some_and(|own| owner != Some(i64::from(own.0))) {
            return Err(DbError::NotFound);
        }
        let page = text(&row, "username")?.ok_or(DbError::NoBrowser)?;
        let page = DeviceId::parse(page).map_err(|_| DbError::NoBrowser)?;
        let name = DisplayName::parse(text(&row, "name")?.unwrap_or_default());
        Ok((page, name.unwrap_or_else(|_| DisplayName::from(number))))
    }
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use super::*;
    use crate::db::tests::open;

    fn number(text: &str) -> ExtensionNumber {
        ExtensionNumber::parse(text).unwrap()
    }

    /// For whoever comes with it, and for whoever came with it a moment ago and changes something.
    #[tokio::test]
    async fn the_secret_of_before_works_until_its_second_and_not_in_it() {
        let (_dir, db) = open().await;
        let [new, old, other] = ["new", "old", "other"].map(SecretHash::of);
        let until: u32 = 1_000_000;
        let insert = "INSERT INTO connections \
                      (id, name, rights, secret_hash, old_secret_hash, old_secret_until, created_at) \
                      VALUES (1, 'Platform', 'people', ?, ?, ?, 0)";
        let insert = sqlx::query(insert).bind(new.to_hex()).bind(old.to_hex());
        insert.bind(until).execute(&db.pool).await.unwrap();
        let at = |seconds: u32| UNIX_EPOCH + Duration::from_secs(seconds.into());
        for (secret, seconds, works) in [
            (&old, until - 1, true),
            (&old, until, false),
            (&old, until + 1, false),
            (&new, until + 1, true),
            (&other, until - 1, false),
        ] {
            let asking = Asking {
                id: ConnectionId(1),
                name: DisplayName::parse("Platform").unwrap(),
                secret: secret.clone(),
                hears_messages: false,
            };
            // The pool has one connection, and it goes back before the next question.
            let still = {
                let mut connection = db.pool.acquire().await.unwrap();
                still_works(&mut connection, &asking, at(seconds)).await
            };
            assert_eq!(still.unwrap(), works, "at {seconds}");
            let let_in = db.connection_with_secret(secret, at(seconds)).await;
            assert_eq!(let_in.unwrap().is_some(), works, "at {seconds}");
        }
    }

    #[test]
    fn rights_are_at_least_one_and_messages_need_people() {
        let named = |names: &[&str]| Rights::named(names.iter().copied());
        let people = Rights {
            people: true,
            ..Rights::default()
        };
        assert_eq!(named(&["people"]), Some(people));
        let all = named(&["messages", "calls", "people"]).unwrap();
        assert_eq!(all.names(), ["calls", "people", "messages"]);
        assert_eq!(named(&["calls"]).unwrap().names(), ["calls"]);
        for bad in [
            &[][..],
            &["messages"],
            &["calls", "messages"],
            &["people", "people"],
            &["dial"],
            &["People"],
        ] {
            assert_eq!(named(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_range_has_the_numbers_between_its_ends_with_as_many_digits() {
        let range = NumberRange::new(number("200"), number("299")).unwrap();
        for inside in ["200", "250", "299"] {
            assert!(range.has(&number(inside)), "{inside}");
        }
        for outside in ["199", "300", "25", "2500", "20"] {
            assert!(!range.has(&number(outside)), "{outside}");
        }
        assert!(NumberRange::new(number("299"), number("200")).is_none());
        assert!(NumberRange::new(number("20"), number("299")).is_none());
        assert!(NumberRange::new(number("200"), number("200")).is_some());
    }
}
