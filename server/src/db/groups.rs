//! Extensions that ring together, and where a call goes that nobody takes.

use std::time::SystemTime;

use ::types::GroupId;
use link::Broken;
use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};

use super::{Action, Caller, Db, DbError, extension_id_from, found, problem, text, unix_seconds};
use crate::types::{DisplayName, ExtensionId, ExtensionNumber, RingSeconds};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub id: GroupId,
    pub name: DisplayName,
    /// `None`: only calls from outside get here.
    pub number: Option<ExtensionNumber>,
    /// In the order in which they were named.
    pub members: Vec<ExtensionId>,
    pub seconds: RingSeconds,
    pub then: Option<Then>,
}

/// Where a call goes that nobody has taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Then {
    Extension(ExtensionId),
    Group(GroupId),
}

/// The same, as somebody asks for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoesTo {
    Extension(ExtensionNumber),
    Group(GroupId),
}

/// A group as somebody asks for it.
#[derive(Debug, Clone)]
pub struct NewGroup {
    pub name: DisplayName,
    pub number: Option<ExtensionNumber>,
    pub members: Vec<ExtensionNumber>,
    pub seconds: RingSeconds,
    pub then: Option<GoesTo>,
}

/// What is `None` stays as it is.
#[derive(Debug, Clone, Default)]
pub struct GroupChange {
    pub name: Option<DisplayName>,
    pub number: Option<Option<ExtensionNumber>>,
    pub members: Option<Vec<ExtensionNumber>>,
    pub seconds: Option<RingSeconds>,
    pub then: Option<Option<GoesTo>>,
}

/// What already has the name or the number that somebody wants to give.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    /// A group has this name.
    Name,
    /// A group has this number.
    ByGroup,
    ByExtension,
    /// An office has this name.
    OfficeName,
    /// Some hours have it.
    HoursName,
    /// Pages from this address can be phones already.
    Origin,
    /// A connection of another system has this name.
    ConnectionName,
}

/// What still needs the extension or the group that somebody wants to remove.
#[derive(Debug, PartialEq, Eq)]
pub struct Uses {
    /// The first ones.
    pub by: Vec<Use>,
    /// How many there are besides.
    pub more: usize,
}

impl Uses {
    pub(super) fn of(mut by: Vec<Use>) -> Self {
        let more = by.len().saturating_sub(USES_TOLD);
        by.truncate(USES_TOLD);
        Self { by, more }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Use {
    pub user: User,
    pub name: String,
    pub why: Why,
}

#[derive(Debug, PartialEq, Eq)]
pub enum User {
    /// Its number, as it is stored.
    Extension(String),
    Group(i64),
    Line(i64),
    /// Of the public network, as it is stored.
    Number(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// It is in this group.
    Member,
    /// Calls that nobody takes go there.
    Then,
    /// Calls to it go there.
    Target,
    /// Calls to it go somewhere else while these hours are closed.
    Hours,
    /// Emergency services reach it when they call back.
    Callback,
    /// It is on this line.
    Line,
    /// People who are called over this line see it.
    MainNumber,
    /// People see it whom this extension calls.
    Shown,
    /// The line belongs to this office.
    Office,
    /// A desk phone of this extension stands in this office.
    DeskPhone,
}

/// Nobody reads more at once.
const USES_TOLD: usize = 10;

impl Db {
    /// Adds a group, and gives its ID.
    pub async fn create_group(&self, by: &Caller, group: &NewGroup) -> Result<GroupId, DbError> {
        self.create_group_at(by, group, SystemTime::now()).await
    }

    async fn create_group_at(
        &self,
        by: &Caller,
        group: &NewGroup,
        now: SystemTime,
    ) -> Result<GroupId, DbError> {
        let mut change = self.begin_site_change(by).await?;
        let tx = &mut change.tx;
        // The clock is in it so that a copy of the database that was put back does not give an ID
        // again that was given after the copy was made.
        let row =
            sqlx::query("UPDATE site SET last_group = max(last_group + 1, ?) RETURNING last_group")
                .bind(unix_seconds(now))
                .fetch_one(&mut **tx)
                .await?;
        let id = u32::try_from(row.try_get::<i64, _>("last_group")?);
        let id = GroupId(id.map_err(|_| DbError::Corrupt("last ID of a group"))?);
        is_free(tx, Some(&group.name), group.number.as_ref(), None).await?;
        sqlx::query("INSERT INTO groups (id, name, number, seconds) VALUES (?, ?, ?, ?)")
            .bind(id.0)
            .bind(group.name.as_str())
            .bind(group.number.as_ref().map(ExtensionNumber::as_str))
            .bind(group.seconds.get())
            .execute(&mut **tx)
            .await?;
        put_members(tx, id, &group.members).await?;
        put_then_of_group(tx, id, group.then.as_ref()).await?;
        self.record_group(tx, by, Action::AddGroup, id, group.name.as_str())
            .await?;
        change.commit().await?;
        Ok(id)
    }

    /// Gives the name that it has now.
    pub async fn change_group(
        &self,
        by: &Caller,
        id: GroupId,
        to: &GroupChange,
    ) -> Result<String, DbError> {
        let mut change = self.begin_site_change(by).await?;
        let tx = &mut change.tx;
        // As it was until now, because that is what people know.
        let name = name_of(tx, id).await?;
        let number = to.number.as_ref().and_then(Option::as_ref);
        is_free(tx, to.name.as_ref(), number, Some(id)).await?;
        if let Some(name) = &to.name {
            sqlx::query("UPDATE groups SET name = ? WHERE id = ?")
                .bind(name.as_str())
                .bind(id.0)
                .execute(&mut **tx)
                .await?;
        }
        if let Some(number) = &to.number {
            sqlx::query("UPDATE groups SET number = ? WHERE id = ?")
                .bind(number.as_ref().map(ExtensionNumber::as_str))
                .bind(id.0)
                .execute(&mut **tx)
                .await?;
        }
        if let Some(seconds) = to.seconds {
            sqlx::query("UPDATE groups SET seconds = ? WHERE id = ?")
                .bind(seconds.get())
                .bind(id.0)
                .execute(&mut **tx)
                .await?;
        }
        if let Some(members) = &to.members {
            put_members(tx, id, members).await?;
        }
        if let Some(then) = &to.then {
            put_then_of_group(tx, id, then.as_ref()).await?;
        }
        self.record_group(tx, by, Action::ChangeGroup, id, &name)
            .await?;
        change.commit().await?;
        Ok(to.name.as_ref().map_or(name, DisplayName::to_string))
    }

    pub async fn delete_group(&self, by: &Caller, id: GroupId) -> Result<(), DbError> {
        let mut change = self.begin_site_change(by).await?;
        let tx = &mut change.tx;
        let name = name_of(tx, id).await?;
        let rows = sqlx::query(
            "SELECT 'extension' AS kind, number, NULL AS id, name, 'then' AS why FROM extensions \
                 WHERE then_group = ?1 \
             UNION ALL \
             SELECT 'group', NULL, id, name, 'then' FROM groups \
                 WHERE then_group = ?1 AND id <> ?1 \
             UNION ALL \
             SELECT 'number', number, NULL, ifnull(name, number), 'target' FROM numbers \
                 WHERE group_id = ?1 OR closed_group_id = ?1 \
             ORDER BY kind, id, number",
        )
        .bind(id.0)
        .fetch_all(&mut **tx)
        .await?;
        nobody_uses_it(&rows)?;
        sqlx::query("DELETE FROM groups WHERE id = ?")
            .bind(id.0)
            .execute(&mut **tx)
            .await?;
        self.record_group(tx, by, Action::RemoveGroup, id, &name)
            .await?;
        change.commit().await
    }

    /// How long this extension rings, and where a call goes then.
    pub async fn change_unanswered(
        &self,
        by: &Caller,
        number: &ExtensionNumber,
        seconds: RingSeconds,
        then: Option<&GoesTo>,
    ) -> Result<(), DbError> {
        let mut change = self.begin_site_change(by).await?;
        let tx = &mut change.tx;
        let (extension, group) = resolve(tx, then).await?;
        let result = sqlx::query(
            "UPDATE extensions SET seconds = ?, then_extension = ?, then_group = ? \
             WHERE number = ?",
        )
        .bind(seconds.get())
        .bind(extension)
        .bind(group)
        .bind(number.as_str())
        .execute(&mut **tx)
        .await?;
        found(result.rows_affected())?;
        let action = Action::ChangeUnanswered;
        self.record(tx, by, action, number.as_str(), None).await?;
        change.commit().await
    }
}

/// Nothing if this extension is not there.
pub(super) async fn nobody_uses_extension(
    connection: &mut SqliteConnection,
    number: &ExtensionNumber,
) -> Result<(), DbError> {
    let rows = sqlx::query(
        "WITH it AS (SELECT id FROM extensions WHERE number = ?) \
         SELECT 'line' AS kind, NULL AS number, id, name, 'callback' AS why FROM lines \
             WHERE callback = (SELECT id FROM it) \
         UNION ALL \
         SELECT 'group', NULL, g.id, g.name, 'member' FROM groups g \
             JOIN group_members m ON m.group_id = g.id WHERE m.extension_id = (SELECT id FROM it) \
         UNION ALL \
         SELECT 'number', number, NULL, ifnull(name, number), 'target' FROM numbers \
             WHERE (SELECT id FROM it) IN (extension_id, closed_extension_id) \
         UNION ALL \
         SELECT 'group', NULL, id, name, 'then' FROM groups \
             WHERE then_extension = (SELECT id FROM it) \
         UNION ALL \
         SELECT 'extension', number, NULL, name, 'then' FROM extensions \
             WHERE then_extension = (SELECT id FROM it) AND id <> (SELECT id FROM it) \
         ORDER BY why, kind, id, number",
    )
    .bind(number.as_str())
    .fetch_all(connection)
    .await?;
    nobody_uses_it(&rows)
}

fn nobody_uses_it(rows: &[SqliteRow]) -> Result<(), DbError> {
    if rows.is_empty() {
        return Ok(());
    }
    let by = rows.iter().map(|row| {
        let number = || {
            let number: &[u8] = row.try_get("number")?;
            Ok::<_, sqlx::Error>(String::from_utf8_lossy(number).into_owned())
        };
        Ok(Use {
            user: match row.try_get("kind")? {
                "extension" => User::Extension(number()?),
                "number" => User::Number(number()?),
                "line" => User::Line(row.try_get("id")?),
                _ => User::Group(row.try_get("id")?),
            },
            name: String::from_utf8_lossy(row.try_get("name")?).into_owned(),
            why: match row.try_get("why")? {
                "member" => Why::Member,
                "target" => Why::Target,
                "callback" => Why::Callback,
                _ => Why::Then,
            },
        })
    });
    let by = by.collect::<Result<_, sqlx::Error>>()?;
    Err(DbError::InUse(Uses::of(by)))
}

/// As it is stored, because an invalid one must not keep a group from being removed.
async fn name_of(connection: &mut SqliteConnection, id: GroupId) -> Result<String, DbError> {
    let row = sqlx::query("SELECT name FROM groups WHERE id = ?")
        .bind(id.0)
        .fetch_optional(connection)
        .await?
        .ok_or(DbError::NotFound)?;
    Ok(String::from_utf8_lossy(row.try_get("name")?).into_owned())
}

/// Whether a group can have this name and this number.
async fn is_free(
    connection: &mut SqliteConnection,
    name: Option<&DisplayName>,
    number: Option<&ExtensionNumber>,
    except: Option<GroupId>,
) -> Result<(), DbError> {
    let except = except.map(|id| id.0);
    if let Some(name) = name {
        let other = sqlx::query("SELECT 1 FROM groups WHERE name = ? AND id IS NOT ?")
            .bind(name.as_str())
            .bind(except)
            .fetch_optional(&mut *connection)
            .await?;
        if other.is_some() {
            return Err(DbError::Taken(Taken::Name));
        }
    }
    if let Some(number) = number {
        no_group_has(connection, number, except).await?;
        let extension = sqlx::query("SELECT 1 FROM extensions WHERE number = ?")
            .bind(number.as_str())
            .fetch_optional(connection)
            .await?;
        if extension.is_some() {
            return Err(DbError::Taken(Taken::ByExtension));
        }
    }
    Ok(())
}

pub(super) async fn no_group_has(
    connection: &mut SqliteConnection,
    number: &ExtensionNumber,
    except: Option<u32>,
) -> Result<(), DbError> {
    let other = sqlx::query("SELECT 1 FROM groups WHERE number = ? AND id IS NOT ?")
        .bind(number.as_str())
        .bind(except)
        .fetch_optional(connection)
        .await?;
    other.map_or(Ok(()), |_| Err(DbError::Taken(Taken::ByGroup)))
}

/// In place of those that it has.
async fn put_members(
    connection: &mut SqliteConnection,
    id: GroupId,
    members: &[ExtensionNumber],
) -> Result<(), DbError> {
    sqlx::query("DELETE FROM group_members WHERE group_id = ?")
        .bind(id.0)
        .execute(&mut *connection)
        .await?;
    for (place, member) in (0_u32..).zip(members) {
        let result = sqlx::query(
            "INSERT INTO group_members (group_id, extension_id, place) \
             SELECT ?, id, ? FROM extensions WHERE number = ?",
        )
        .bind(id.0)
        .bind(place)
        .bind(member.as_str())
        .execute(&mut *connection)
        .await?;
        if result.rows_affected() == 0 {
            return Err(DbError::NoSuchMember(place));
        }
    }
    Ok(())
}

async fn put_then_of_group(
    connection: &mut SqliteConnection,
    id: GroupId,
    then: Option<&GoesTo>,
) -> Result<(), DbError> {
    let (extension, group) = resolve(connection, then).await?;
    sqlx::query("UPDATE groups SET then_extension = ?, then_group = ? WHERE id = ?")
        .bind(extension)
        .bind(group)
        .bind(id.0)
        .execute(connection)
        .await?;
    Ok(())
}

/// The IDs of the extension or the group, for its two columns.
async fn resolve(
    connection: &mut SqliteConnection,
    then: Option<&GoesTo>,
) -> Result<(Option<String>, Option<u32>), DbError> {
    match then {
        None => Ok((None, None)),
        Some(GoesTo::Extension(number)) => {
            let row = sqlx::query("SELECT id FROM extensions WHERE number = ?")
                .bind(number.as_str())
                .fetch_optional(connection)
                .await?
                .ok_or(DbError::NoSuchTarget)?;
            Ok((Some(row.try_get("id")?), None))
        }
        Some(GoesTo::Group(id)) => {
            let group = name_of(connection, *id).await;
            group.map_err(|error| match error {
                DbError::NotFound => DbError::NoSuchTarget,
                other => other,
            })?;
            Ok((None, Some(id.0)))
        }
    }
}

/// Those that the engine can be given, in the order of their IDs.
pub(super) async fn read_groups(
    connection: &mut SqliteConnection,
    problems: &mut Vec<Broken>,
) -> Result<Vec<Group>, DbError> {
    let rows = sqlx::query(
        "SELECT g.id, g.name, g.number, g.seconds, g.then_extension, g.then_group, m.extension_id \
         FROM groups g LEFT JOIN group_members m ON m.group_id = g.id ORDER BY g.id, m.place",
    )
    .fetch_all(connection)
    .await?;
    let mut groups: Vec<Group> = Vec::new();
    let mut last = None;
    for row in &rows {
        let id: i64 = row.try_get("id")?;
        if last != Some(id) {
            last = Some(id);
            let Ok(id) = u32::try_from(id) else {
                let row = format!("group {id}");
                problems.push(problem(row, "Left out: its ID is not valid."));
                continue;
            };
            groups.push(group_from(row, GroupId(id), problems)?);
        }
        // Rows of a group that is left out come here too.
        let group = groups.last_mut();
        let Some(group) = group.filter(|group| i64::from(group.id.0) == id) else {
            continue;
        };
        if text(row, "extension_id")?.is_none() {
            continue;
        }
        match extension_id_from(row, "extension_id")? {
            Some(member) => group.members.push(member),
            None => {
                let row = format!("group {}", group.name);
                problems.push(problem(row, "Without a member whose ID is not valid."));
            }
        }
    }
    Ok(groups)
}

fn group_from(row: &SqliteRow, id: GroupId, problems: &mut Vec<Broken>) -> Result<Group, DbError> {
    let name = DisplayName::parse(text(row, "name")?.unwrap_or_default());
    let name = name.unwrap_or_else(|_| {
        let row = format!("group {id}");
        problems.push(problem(row, "Shows its ID: its name is not valid."));
        DisplayName::parse(&id.to_string()).expect("a number is a name")
    });
    let number = text(row, "number")?.and_then(|number| {
        let number = ExtensionNumber::parse(number);
        number
            .inspect_err(|_| {
                let row = format!("group {name}");
                problems.push(problem(row, "Nobody can dial it: its number is not valid."));
            })
            .ok()
    });
    Ok(Group {
        id,
        number,
        members: Vec::new(),
        seconds: seconds_from(row, || format!("group {name}"), problems)?,
        then: then_from(row, || format!("group {name}"), problems)?,
        name,
    })
}

/// How long somebody's phones ring.
pub(super) fn seconds_from(
    row: &SqliteRow,
    whose: impl Fn() -> String,
    problems: &mut Vec<Broken>,
) -> Result<RingSeconds, DbError> {
    let seconds = RingSeconds::parse(row.try_get("seconds")?);
    Ok(seconds.unwrap_or_else(|_| {
        let rule = "Rings as long as others: its time is not valid.";
        problems.push(problem(whose(), rule));
        RingSeconds::default()
    }))
}

/// Where a call goes that nobody takes.
pub(super) fn then_from(
    row: &SqliteRow,
    whose: impl Fn() -> String,
    problems: &mut Vec<Broken>,
) -> Result<Option<Then>, DbError> {
    let extension = text(row, "then_extension")?;
    let group: Option<i64> = row.try_get("then_group")?;
    let then = match (extension, group) {
        (None, None) => return Ok(None),
        (Some(_), None) => extension_id_from(row, "then_extension")?.map(Then::Extension),
        (None, Some(group)) => u32::try_from(group).ok().map(|id| Then::Group(GroupId(id))),
        (Some(_), Some(_)) => None,
    };
    if then.is_none() {
        let row = format!("then of {}", whose());
        problems.push(problem(row, "Left out: it is not valid."));
    }
    Ok(then)
}

#[cfg(test)]
mod tests;
