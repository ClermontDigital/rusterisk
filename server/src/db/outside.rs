//! Who can call outside: the number that people see then, and for how many minutes in 24 hours.

use std::collections::HashSet;

use ::types::FullNumber;
use link::ShownIn;
use sqlx::{Row, SqliteConnection};

use super::{
    Action, DbError,
    changes::{Changed, What},
    groups::{Use, User, Uses, Why},
    lines::{Given, LineError, Place, Word, read_limits},
};
use crate::types::ExtensionNumber;

/// As the API calls them.
const SHOWS_FIELD: &str = "shows";
const MINUTES_FIELD: &str = "minutes_a_day";

/// Both of them, as somebody asks for them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outside {
    /// `None`: the main number of the line.
    pub shows: Option<FullNumber>,
    /// `None`: as many as everybody has. 0: nobody outside but emergency services.
    pub minutes_a_day: Option<u32>,
}

/// The minutes of an extension, before and after a change.
struct Minutes {
    before: u32,
    after: u32,
}

pub(super) async fn change_outside(
    connection: &mut SqliteConnection,
    given: &Given<'_>,
    extension: &ExtensionNumber,
    to: &Outside,
) -> Result<Changed, DbError> {
    let row = sqlx::query("SELECT name, shows, minutes_a_day FROM extensions WHERE number = ?")
        .bind(extension.as_str())
        .fetch_optional(&mut *connection)
        .await?
        .ok_or(DbError::NotFound)?;
    let shown: Option<&[u8]> = row.try_get("shows")?;
    let shown = shown.map(|number| String::from_utf8_lossy(number).into_owned());
    let own: Option<i64> = row.try_get("minutes_a_day")?;
    // As when it is read for the engine.
    let own = own.map(|minutes| u32::try_from(minutes).unwrap_or(0));
    let limits = read_limits(connection, &mut Vec::new()).await?;
    // Before the first line, nobody can call outside.
    let everybody = limits.map_or(0, |limits| limits.extension_minutes_a_day);
    let minutes = Minutes {
        before: own.unwrap_or(everybody),
        after: to.minutes_a_day.unwrap_or(everybody),
    };
    let shows = to.shows.as_ref().map(FullNumber::to_string);
    let is_more = minutes.after > minutes.before;
    if is_more || (shows.is_some() && shows != shown) {
        given.rules.may_open()?;
    }
    if is_more && let Some(minutes) = to.minutes_a_day {
        given.rules.allow_minutes(MINUTES_FIELD, minutes)?;
    }
    if let Some(number) = &to.shows {
        can_be_seen(connection, number).await?;
    }
    sqlx::query("UPDATE extensions SET shows = ?, minutes_a_day = ? WHERE number = ?")
        .bind(&shows)
        .bind(to.minutes_a_day)
        .bind(extension.as_str())
        .execute(connection)
        .await?;
    let mut changed = Changed::of(Action::ChangeOutside);
    changed.note(What::Shows, shown, shows);
    let text = |minutes: Option<u32>| minutes.map(|it| it.to_string());
    changed.note(What::OwnMinutesADay, text(own), text(to.minutes_a_day));
    let name = String::from_utf8_lossy(row.try_get("name")?).into_owned();
    changed.extension = Some((extension.to_string(), name));
    changed.has_more_minutes = is_more;
    Ok(changed)
}

/// Whether people who are called can see this number.
async fn can_be_seen(
    connection: &mut SqliteConnection,
    number: &FullNumber,
) -> Result<(), DbError> {
    let place = Place::field(SHOWS_FIELD);
    let row = sqlx::query(
        "SELECT l.shown_in, l.main_number FROM numbers n JOIN lines l ON l.id = n.line \
         WHERE n.number = ?",
    )
    .bind(number.as_str())
    .fetch_optional(connection)
    .await?
    .ok_or(LineError::NoSuchNumber(place))?;
    if !number.can_be_shown() {
        return Err(LineError::NotShowable(place).into());
    }
    let main_number: &[u8] = row.try_get("main_number")?;
    let shown_in: &[u8] = row.try_get("shown_in")?;
    if shown_in == ShownIn::Nowhere.word().as_bytes() && main_number != number.as_str().as_bytes() {
        return Err(LineError::NeverShown(place).into());
    }
    Ok(())
}

/// Whoever can call people outside, once lines are used. There are no limits until the first line,
/// and so nobody can.
pub(super) struct Callers(HashSet<Vec<u8>>);

impl Callers {
    pub async fn read(connection: &mut SqliteConnection) -> Result<Self, DbError> {
        let rows = sqlx::query(
            "SELECT e.id FROM extensions e JOIN limits l \
             WHERE l.minutes_a_day > 0 AND l.allowed <> '' \
             AND coalesce(e.minutes_a_day, l.extension_minutes_a_day) > 0",
        )
        .fetch_all(connection)
        .await?;
        let ids = rows.iter().map(|row| row.try_get("id"));
        Ok(Self(ids.collect::<Result<_, _>>()?))
    }

    pub fn has(&self, extension_id: &str) -> bool {
        self.0.contains(extension_id.as_bytes())
    }

    /// How many can do it now who could not before, and how many phones they have. Nobody had to
    /// confirm any of those, so somebody has to look at them. The same goes for a pairing code that
    /// nobody has used yet, which nobody would see there. So it ends.
    pub async fn news(
        &self,
        connection: &mut SqliteConnection,
    ) -> Result<Option<(i64, i64)>, DbError> {
        let now = Self::read(connection).await?;
        let (mut extensions, mut phones) = (0, 0);
        for id in now.0.difference(&self.0) {
            let row = sqlx::query(
                "SELECT (SELECT count(*) FROM devices WHERE extension_id = CAST(?1 AS TEXT)) \
                      + (SELECT count(*) FROM browsers WHERE extension_id = CAST(?1 AS TEXT)) \
                 AS phones",
            )
            .bind(id)
            .fetch_one(&mut *connection)
            .await?;
            extensions += 1;
            phones += row.try_get::<i64, _>("phones")?;
            sqlx::query("DELETE FROM pairing_codes WHERE extension_id = CAST(? AS TEXT)")
                .bind(id)
                .execute(&mut *connection)
                .await?;
        }
        Ok((extensions > 0).then_some((extensions, phones)))
    }
}

/// The extensions that show a number which nobody can see: it is on no line, or on one that always
/// shows its main number.
pub(super) struct Unseen(Vec<(String, String)>);

impl Unseen {
    pub async fn read(connection: &mut SqliteConnection) -> Result<Self, DbError> {
        let rows = sqlx::query(
            "SELECT e.number, e.name FROM extensions e LEFT JOIN numbers n ON n.number = e.shows \
             LEFT JOIN lines l ON l.id = n.line WHERE e.shows IS NOT NULL \
             AND (l.id IS NULL OR (l.shown_in = 'nowhere' AND l.main_number <> e.shows)) \
             ORDER BY length(e.number), e.number",
        )
        .fetch_all(connection)
        .await?;
        let mut unseen = Vec::with_capacity(rows.len());
        for row in &rows {
            let (number, name): (&[u8], &[u8]) = (row.try_get("number")?, row.try_get("name")?);
            let [number, name] = [number, name].map(|it| String::from_utf8_lossy(it).into_owned());
            unseen.push((number, name));
        }
        Ok(Self(unseen))
    }

    /// Whoever takes a number away, or puts it somewhere else, has to say first what these show.
    pub fn may_become(&self, after: Self) -> Result<(), DbError> {
        let before: HashSet<_> = self.0.iter().map(|(number, _)| number).collect();
        let new = after.0.into_iter();
        let new = new.filter(|(number, _)| !before.contains(number));
        let used: Vec<_> = new
            .map(|(number, name)| Use {
                user: User::Extension(number),
                name,
                why: Why::Shown,
            })
            .collect();
        if used.is_empty() {
            Ok(())
        } else {
            Err(DbError::InUse(Uses::of(used)))
        }
    }
}

#[cfg(test)]
mod tests;
