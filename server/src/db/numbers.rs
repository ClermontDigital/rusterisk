//! Our numbers in the public network, and where a call to each of them goes. The main number of a
//! line comes and goes with the line.

use ::types::{Dialled, FullNumber, TrunkId, limits::NUMBERS};
use sqlx::{Row, SqliteConnection};

use super::{
    Action, Caller, Db, DbError,
    changes::{Changed, LineIs, What},
    found,
    groups::{Use, User, Uses, Why},
    lines::{
        Given, InWords, Line, LineError, NumberGoesTo, Place, WhenClosedGoesTo, closed_in_words,
        insert_number, is_new_number, line, office_of_line, our_number, resolve, resolve_closed,
        some_of, target_in_words,
    },
};
use crate::types::DisplayName;

/// How many one request can be about. The letter of a provider has 100 at most in one block.
pub const NUMBERS_AT_ONCE: usize = 100;

/// As the API calls them.
const NUMBERS_FIELD: &str = "numbers";
const NUMBER_FIELD: &str = "numbers.number";
const TARGET_FIELD: &str = "numbers.target";
const HOURS_FIELD: &str = "numbers.when_closed.hours";
const CLOSED_FIELD: &str = "numbers.when_closed.target";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewNumbers {
    pub line: TrunkId,
    pub numbers: Vec<NewNumber>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewNumber {
    pub number: Dialled,
    pub name: Option<DisplayName>,
    pub target: NumberGoesTo,
    /// `None`: always there.
    pub when_closed: Option<WhenClosedGoesTo>,
}

/// The same for all of them. What is `None` stays as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumbersChange {
    pub numbers: Vec<FullNumber>,
    pub line: Option<TrunkId>,
    pub target: Option<NumberGoesTo>,
    pub when_closed: Option<Option<WhenClosedGoesTo>>,
}

impl Db {
    /// Only the name, which nobody has to confirm.
    pub async fn rename_number(
        &self,
        by: &Caller,
        number: &FullNumber,
        name: Option<&DisplayName>,
    ) -> Result<(), DbError> {
        let mut change = self.begin_site_change(by).await?;
        let tx = &mut change.tx;
        let result = sqlx::query("UPDATE numbers SET name = ? WHERE number = ?")
            .bind(name.map(DisplayName::as_str))
            .bind(number.as_str())
            .execute(&mut **tx)
            .await?;
        found(result.rows_affected())?;
        self.record_number(tx, by, Action::RenameNumber, number)
            .await?;
        change.commit().await
    }
}

/// Adds all of them, or none.
pub(super) async fn add_numbers(
    connection: &mut SqliteConnection,
    given: &Given<'_>,
    new: &NewNumbers,
) -> Result<Changed, DbError> {
    given.rules.may_open()?;
    let line = existing_line(connection, new.line).await?;
    let there: i64 = sqlx::query_scalar("SELECT count(*) FROM numbers")
        .fetch_one(&mut *connection)
        .await?;
    let all = usize::try_from(there).ok();
    let all = all.and_then(|there| there.checked_add(new.numbers.len()));
    if all.is_none_or(|all| all > NUMBERS) {
        return Err(LineError::NumbersFull.into());
    }
    let home = office_of_line(connection, line.office).await?;
    let (mut added, mut targets, mut closed) = (Vec::new(), Vec::new(), Vec::new());
    for (at, one) in new.numbers.iter().enumerate() {
        let place = Place::at(NUMBER_FIELD, at);
        let number = our_number(&one.number, home.area_code, place)?;
        if added.contains(&number) {
            return Err(LineError::NumberTwice(place).into());
        }
        is_new_number(connection, &number, place).await?;
        let (name, target) = (one.name.as_ref(), Place::at(TARGET_FIELD, at));
        insert_number(connection, &number, line.id, name, &one.target, target).await?;
        targets.push(InWords { connection }.goes_to(&one.target).await?);
        if let Some(to) = &one.when_closed {
            let (hours, target) = (Place::at(HOURS_FIELD, at), Place::at(CLOSED_FIELD, at));
            put_when_closed(connection, &number, Some(to), hours, target).await?;
            closed.push(InWords { connection }.when_closed(to).await?);
        }
        added.push(number);
    }
    let mut changed = Changed::of(Action::AddNumbers);
    changed.numbers = added.iter().map(FullNumber::to_string).collect();
    changed.note(What::Targets, None, Some(each_once(targets)));
    changed.note(What::WhenClosed, None, some_if_any(closed));
    changed.line = Some(LineIs::of(&line));
    Ok(changed)
}

/// Another line for them, or another place for calls to them.
pub(super) async fn change_numbers(
    connection: &mut SqliteConnection,
    to: &NumbersChange,
) -> Result<Changed, DbError> {
    let known = all_known(connection, &to.numbers).await?;
    let mut changed = Changed::about(Action::ChangeNumbers, &known);
    if let Some(id) = to.line {
        let line = existing_line(connection, id).await?;
        no_line_needs(known.iter().filter(|it| it.line.id != id))?;
        for it in &known {
            sqlx::query("UPDATE numbers SET line = ? WHERE number = ?")
                .bind(id.0)
                .bind(it.number.as_str())
                .execute(&mut *connection)
                .await?;
        }
        changed.note(
            What::Line,
            Some(lines_of(&known)),
            Some(line.name.to_string()),
        );
        changed.line = Some(LineIs::of(&line));
    }
    if let Some(target) = &to.target {
        let (goes_to, extension, group) =
            resolve(connection, target, Place::field("target")).await?;
        for it in &known {
            sqlx::query(
                "UPDATE numbers SET goes_to = ?, extension_id = ?, group_id = ? WHERE number = ?",
            )
            .bind(goes_to)
            .bind(extension.map(|id| id.to_string()))
            .bind(group.map(|id| id.0))
            .bind(it.number.as_str())
            .execute(&mut *connection)
            .await?;
        }
        let after = InWords { connection }.goes_to(target).await?;
        changed.note(What::Targets, Some(targets_of(&known)), Some(after));
    }
    if let Some(to) = &to.when_closed {
        let hours = Place::field("when_closed.hours");
        let target = Place::field("when_closed.target");
        for it in &known {
            put_when_closed(connection, &it.number, to.as_ref(), hours, target).await?;
        }
        let after = match to {
            Some(to) => Some(InWords { connection }.when_closed(to).await?),
            None => None,
        };
        changed.note(What::WhenClosed, closed_of(&known), after);
    }
    Ok(changed)
}

/// Whoever calls one of them then hears that it is not in use, or whatever the provider says.
pub(super) async fn remove_numbers(
    connection: &mut SqliteConnection,
    numbers: &[FullNumber],
) -> Result<Changed, DbError> {
    let known = all_known(connection, numbers).await?;
    no_line_needs(known.iter())?;
    for it in &known {
        sqlx::query("DELETE FROM numbers WHERE number = ?")
            .bind(it.number.as_str())
            .execute(&mut *connection)
            .await?;
    }
    let mut changed = Changed::about(Action::RemoveNumbers, &known);
    changed.note(What::Line, Some(lines_of(&known)), None);
    changed.note(What::Targets, Some(targets_of(&known)), None);
    changed.note(What::WhenClosed, closed_of(&known), None);
    Ok(changed)
}

/// Where calls to this number go while hours are closed, or nowhere else.
async fn put_when_closed(
    connection: &mut SqliteConnection,
    number: &FullNumber,
    to: Option<&WhenClosedGoesTo>,
    hours: Place,
    target: Place,
) -> Result<(), DbError> {
    let columns = resolve_closed(connection, to, hours, target).await?;
    sqlx::query(
        "UPDATE numbers SET hours = ?, closed_goes_to = ?, closed_extension_id = ?, \
         closed_group_id = ? WHERE number = ?",
    )
    .bind(columns.hours)
    .bind(columns.goes_to)
    .bind(columns.extension)
    .bind(columns.group)
    .bind(number.as_str())
    .execute(connection)
    .await?;
    Ok(())
}

/// One that is there.
pub(super) struct Known {
    number: FullNumber,
    is_main: bool,
    line: LineIs,
    /// In words.
    goes_to: String,
    when_closed: Option<String>,
}

impl Changed {
    fn about(action: Action, known: &[Known]) -> Self {
        let mut changed = Self::of(action);
        changed.numbers = known.iter().map(|it| it.number.to_string()).collect();
        let mut lines = known.iter().map(|it| &it.line);
        let first = lines.next();
        changed.line = first
            .filter(|first| lines.all(|other| other.id == first.id))
            .cloned();
        changed
    }
}

async fn all_known(
    connection: &mut SqliteConnection,
    numbers: &[FullNumber],
) -> Result<Vec<Known>, DbError> {
    let mut all: Vec<Known> = Vec::new();
    for (at, number) in numbers.iter().enumerate() {
        let place = Place::at(NUMBERS_FIELD, at);
        if all.iter().any(|it| it.number == *number) {
            return Err(LineError::NumberTwice(place).into());
        }
        let known = known(connection, number).await?;
        all.push(known.ok_or(LineError::NoSuchNumber(place))?);
    }
    Ok(all)
}

/// Names as they are stored, because one that is not valid must not keep a number where it is.
async fn known(
    connection: &mut SqliteConnection,
    number: &FullNumber,
) -> Result<Option<Known>, DbError> {
    let row = sqlx::query(
        "SELECT n.line, n.goes_to, l.name, l.server, l.main_number, e.number AS extension, \
         g.name AS group_name, h.name AS hours_name, n.closed_goes_to, \
         c.number AS closed_extension, d.name AS closed_group \
         FROM numbers n JOIN lines l ON l.id = n.line \
         LEFT JOIN extensions e ON e.id = n.extension_id LEFT JOIN groups g ON g.id = n.group_id \
         LEFT JOIN hours h ON h.id = n.hours \
         LEFT JOIN extensions c ON c.id = n.closed_extension_id \
         LEFT JOIN groups d ON d.id = n.closed_group_id \
         WHERE n.number = ?",
    )
    .bind(number.as_str())
    .fetch_optional(connection)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let words = |name| {
        let text: Option<&[u8]> = row.try_get(name)?;
        Ok::<_, sqlx::Error>(text.map(|text| String::from_utf8_lossy(text).into_owned()))
    };
    let word = |name| Ok::<_, sqlx::Error>(words(name)?.unwrap_or_default());
    let main_number = word("main_number")?;
    let who = words("extension")?.or(words("group_name")?);
    let when_closed = match words("hours_name")? {
        None => None,
        Some(hours) => {
            let who = words("closed_extension")?.or(words("closed_group")?);
            let target = target_in_words(&word("closed_goes_to")?, &who.unwrap_or_default());
            Some(closed_in_words(&target, &hours))
        }
    };
    Ok(Some(Known {
        number: number.clone(),
        is_main: main_number == number.as_str(),
        line: LineIs {
            id: TrunkId(row.try_get("line")?),
            name: word("name")?,
            server: word("server")?,
            main_number,
        },
        goes_to: target_in_words(&word("goes_to")?, &who.unwrap_or_default()),
        when_closed,
    }))
}

/// A main number stays with its line. Somebody has to choose another one first.
fn no_line_needs<'a>(numbers: impl Iterator<Item = &'a Known>) -> Result<(), DbError> {
    let main = numbers.filter(|it| it.is_main);
    let used: Vec<_> = main
        .map(|it| Use {
            user: User::Line(it.line.id.0.into()),
            name: it.line.name.clone(),
            why: Why::MainNumber,
        })
        .collect();
    if used.is_empty() {
        Ok(())
    } else {
        Err(DbError::InUse(Uses::of(used)))
    }
}

async fn existing_line(connection: &mut SqliteConnection, id: TrunkId) -> Result<Line, DbError> {
    line(connection, id).await.map_err(|error| match error {
        DbError::NotFound => LineError::NoSuchLine.into(),
        other => other,
    })
}

fn lines_of(known: &[Known]) -> String {
    each_once(known.iter().map(|it| it.line.name.clone()).collect())
}

fn targets_of(known: &[Known]) -> String {
    each_once(known.iter().map(|it| it.goes_to.clone()).collect())
}

/// `None` if none of them depends on hours.
fn closed_of(known: &[Known]) -> Option<String> {
    some_if_any(
        known
            .iter()
            .filter_map(|it| it.when_closed.clone())
            .collect(),
    )
}

fn some_if_any(all: Vec<String>) -> Option<String> {
    (!all.is_empty()).then(|| each_once(all))
}

fn each_once(all: Vec<String>) -> String {
    let mut once: Vec<String> = Vec::new();
    for one in all {
        if !once.contains(&one) {
            once.push(one);
        }
    }
    some_of(once)
}

#[cfg(test)]
mod tests;
