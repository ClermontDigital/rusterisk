//! When somebody is there. Calls to a number can go somewhere else at all other times.

use std::time::SystemTime;

use ::types::{
    ScheduleId,
    limits::{OPENINGS_PER_DAY, SPECIAL_DAYS},
};
use jiff::{civil::Date, tz::TimeZone};
use link::{Broken, Day, Hours as Opening, Open, Schedule, SpecialDay, TimeOfDay};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};

use super::{
    Action, Caller, Db, DbError,
    groups::{Taken, Use, User, Uses, Why},
    lines::Place,
    problem, text, unix_seconds,
};
use crate::types::DisplayName;

/// The hours of an office, of one department, or of whoever else has some.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hours {
    pub id: ScheduleId,
    pub plan: HoursPlan,
}

/// All that somebody can say about them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoursPlan {
    pub name: DisplayName,
    /// The name of a time zone. `None`: the one of the site.
    pub zone: Option<Box<str>>,
    pub week: Vec<WeekOpening>,
    /// These count in place of the day of the week.
    pub special: Vec<NamedDay>,
}

/// As the API and the database write it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeekOpening {
    #[serde(with = "DayWord")]
    pub day: Day,
    pub from: TimeOfDay,
    pub to: TimeOfDay,
}

/// A day that differs, such as a public holiday.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamedDay {
    pub date: Date,
    #[serde(deserialize_with = "Option::deserialize")]
    pub name: Option<DisplayName>,
    /// Empty: closed all day.
    pub open: Vec<Opening>,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Day", rename_all = "snake_case")]
enum DayWord {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

/// Why hours cannot be like this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoursError {
    NoSuchZone,
    /// It ends before it has begun, or another one of this day has not ended by then.
    Opening(Place),
    /// A day has more than so many.
    TooManyOpenings(Place),
    TooManyDays,
    /// This day is in there already.
    DayTwice(Place),
    /// There are no such hours.
    NotThere(Place),
    /// Somebody has changed them since they were read.
    ChangedElsewhere,
}

impl From<HoursError> for DbError {
    fn from(error: HoursError) -> Self {
        Self::Hours(error)
    }
}

/// As the API calls them.
const WEEK: &str = "week";
const SPECIAL: &str = "special";

impl HoursPlan {
    /// A name for what they are like now. Whoever changes them says which ones they have read,
    /// because a change takes the place of everything, and would put back unseen what somebody
    /// else has changed meanwhile.
    pub fn version(&self) -> String {
        let mut hash = Sha256::new();
        let zone = self.zone.as_deref();
        let texts = [
            Some(self.name.as_str().to_owned()),
            zone.map(str::to_owned),
            serde_json::to_string(&self.week).ok(),
            serde_json::to_string(&self.special).ok(),
        ];
        for text in texts {
            // Nothing is not the same as an empty text, and no text runs into the next.
            hash.update([u8::from(text.is_some())]);
            let text = text.unwrap_or_default();
            hash.update(u64::try_from(text.len()).unwrap_or(u64::MAX).to_be_bytes());
            hash.update(text.as_bytes());
        }
        let hash = hash.finalize();
        hash.iter()
            .take(8)
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// The rules of the engine, and that no two openings of a day overlap: that would be a slip of
    /// whoever has typed them.
    fn check(&self) -> Result<(), HoursError> {
        let zone = self.zone.as_deref();
        if zone.is_some_and(|zone| TimeZone::get(zone).is_err()) {
            return Err(HoursError::NoSuchZone);
        }
        let mut days: Vec<(Day, Vec<Opening>)> = Vec::new();
        for (at, WeekOpening { day, from, to }) in self.week.iter().enumerate() {
            let place = Place::at(WEEK, at);
            let new = Opening {
                from: *from,
                to: *to,
            };
            match days.iter_mut().find(|(other, _)| other == day) {
                Some((_, openings)) => add_opening(openings, new, place)?,
                None => {
                    let mut openings = Vec::new();
                    add_opening(&mut openings, new, place)?;
                    days.push((*day, openings));
                }
            }
        }
        if self.special.len() > SPECIAL_DAYS {
            return Err(HoursError::TooManyDays);
        }
        for (at, day) in self.special.iter().enumerate() {
            let place = Place::at(SPECIAL, at);
            let before = self.special.iter().take(at);
            if before.map(|it| it.date).any(|date| date == day.date) {
                return Err(HoursError::DayTwice(place));
            }
            let mut openings = Vec::new();
            for opening in &day.open {
                add_opening(&mut openings, *opening, place)?;
            }
        }
        Ok(())
    }

    /// As the engine and `is_open` know them. `site` is the zone of the site.
    pub fn schedule(&self, id: ScheduleId, site: &str) -> Schedule {
        let week = self.week.iter();
        let special = self.special.iter();
        Schedule {
            id,
            name: self.name.clone(),
            zone: self.zone.clone().unwrap_or_else(|| site.into()),
            week: week
                .map(|&WeekOpening { day, from, to }| Open {
                    day,
                    hours: Opening { from, to },
                })
                .collect(),
            special: special
                .map(|day| SpecialDay {
                    date: day.date,
                    open: day.open.clone(),
                })
                .collect(),
        }
    }
}

fn add_opening(day: &mut Vec<Opening>, new: Opening, place: Place) -> Result<(), HoursError> {
    let overlaps = |other: &Opening| new.from < other.to && other.from < new.to;
    if new.from >= new.to || day.iter().any(overlaps) {
        return Err(HoursError::Opening(place));
    }
    if day.len() >= OPENINGS_PER_DAY {
        return Err(HoursError::TooManyOpenings(place));
    }
    day.push(new);
    Ok(())
}

impl Db {
    /// Adds some, and gives their ID.
    pub async fn create_hours(&self, by: &Caller, plan: &HoursPlan) -> Result<ScheduleId, DbError> {
        self.create_hours_at(by, plan, SystemTime::now()).await
    }

    async fn create_hours_at(
        &self,
        by: &Caller,
        plan: &HoursPlan,
        now: SystemTime,
    ) -> Result<ScheduleId, DbError> {
        plan.check()?;
        let mut change = self.begin_site_change(by).await?;
        let tx = &mut change.tx;
        // As with a group: no ID comes twice, not even after a copy was put back.
        let row =
            sqlx::query("UPDATE site SET last_hours = max(last_hours + 1, ?) RETURNING last_hours")
                .bind(unix_seconds(now))
                .fetch_one(&mut **tx)
                .await?;
        let id = u32::try_from(row.try_get::<i64, _>("last_hours")?);
        let id = ScheduleId(id.map_err(|_| DbError::Corrupt("last ID of hours"))?);
        is_free(tx, &plan.name, None).await?;
        sqlx::query("INSERT INTO hours (id, name, zone, week, special) VALUES (?, ?, ?, ?, ?)")
            .bind(id.0)
            .bind(plan.name.as_str())
            .bind(plan.zone.as_deref())
            .bind(written(&plan.week)?)
            .bind(written(&plan.special)?)
            .execute(&mut **tx)
            .await?;
        self.record_hours(tx, by, Action::AddHours, id, plan.name.as_str())
            .await?;
        change.commit().await?;
        Ok(id)
    }

    /// Everything about them at once, because a week is only right as a whole. `read` is the
    /// version that whoever asks has seen. If they are others by now, nothing changes.
    pub async fn change_hours(
        &self,
        by: &Caller,
        id: ScheduleId,
        (to, read): (&HoursPlan, &str),
    ) -> Result<(), DbError> {
        to.check()?;
        let mut change = self.begin_site_change(by).await?;
        let tx = &mut change.tx;
        // As it was until now, because that is what people know.
        let name = name_of(tx, id).await?;
        let row = sqlx::query("SELECT * FROM hours WHERE id = ?")
            .bind(id.0)
            .fetch_one(&mut **tx)
            .await?;
        // Hours that are not valid are in no list, so nobody can have read them.
        if plan_from(&row)?.is_some_and(|now| now.version() != read) {
            return Err(HoursError::ChangedElsewhere.into());
        }
        is_free(tx, &to.name, Some(id)).await?;
        sqlx::query("UPDATE hours SET name = ?, zone = ?, week = ?, special = ? WHERE id = ?")
            .bind(to.name.as_str())
            .bind(to.zone.as_deref())
            .bind(written(&to.week)?)
            .bind(written(&to.special)?)
            .bind(id.0)
            .execute(&mut **tx)
            .await?;
        self.record_hours(tx, by, Action::ChangeHours, id, &name)
            .await?;
        change.commit().await
    }

    pub async fn delete_hours(&self, by: &Caller, id: ScheduleId) -> Result<(), DbError> {
        let mut change = self.begin_site_change(by).await?;
        let tx = &mut change.tx;
        let name = name_of(tx, id).await?;
        let rows = sqlx::query(
            "SELECT number, ifnull(name, number) AS name FROM numbers WHERE hours = ? \
             ORDER BY number",
        )
        .bind(id.0)
        .fetch_all(&mut **tx)
        .await?;
        let by_numbers = rows.iter().map(|row| {
            let word = |name| {
                let word: &[u8] = row.try_get(name)?;
                Ok::<_, sqlx::Error>(String::from_utf8_lossy(word).into_owned())
            };
            Ok(Use {
                user: User::Number(word("number")?),
                name: word("name")?,
                why: Why::Hours,
            })
        });
        let used: Vec<_> = by_numbers.collect::<Result<_, sqlx::Error>>()?;
        if !used.is_empty() {
            return Err(DbError::InUse(Uses::of(used)));
        }
        sqlx::query("DELETE FROM hours WHERE id = ?")
            .bind(id.0)
            .execute(&mut **tx)
            .await?;
        self.record_hours(tx, by, Action::RemoveHours, id, &name)
            .await?;
        change.commit().await
    }
}

/// As it is stored, because an invalid one must not keep hours from being changed or removed.
pub(super) async fn name_of(
    connection: &mut SqliteConnection,
    id: ScheduleId,
) -> Result<String, DbError> {
    let row = sqlx::query("SELECT name FROM hours WHERE id = ?")
        .bind(id.0)
        .fetch_optional(connection)
        .await?
        .ok_or(DbError::NotFound)?;
    Ok(String::from_utf8_lossy(row.try_get("name")?).into_owned())
}

async fn is_free(
    connection: &mut SqliteConnection,
    name: &DisplayName,
    except: Option<ScheduleId>,
) -> Result<(), DbError> {
    let other = sqlx::query("SELECT 1 FROM hours WHERE name = ? AND id IS NOT ?")
        .bind(name.as_str())
        .bind(except.map(|id| id.0))
        .fetch_optional(connection)
        .await?;
    other.map_or(Ok(()), |_| Err(DbError::Taken(Taken::HoursName)))
}

fn written(openings: &impl Serialize) -> Result<String, DbError> {
    serde_json::to_string(openings).map_err(|_| DbError::Corrupt("hours"))
}

/// In the order of their names. Those that are not valid are left out, and calls go then as if
/// somebody were there.
pub(super) async fn read_hours(
    connection: &mut SqliteConnection,
    problems: &mut Vec<Broken>,
) -> Result<Vec<Hours>, DbError> {
    let rows = sqlx::query("SELECT * FROM hours ORDER BY name, id")
        .fetch_all(connection)
        .await?;
    let mut all = Vec::new();
    for row in &rows {
        let id: i64 = row.try_get("id")?;
        match (u32::try_from(id), plan_from(row)?) {
            (Ok(id), Some(plan)) => all.push(Hours {
                id: ScheduleId(id),
                plan,
            }),
            _ => {
                let name = text(row, "name")?.and_then(|name| DisplayName::parse(name).ok());
                let name = name.map_or_else(|| id.to_string(), |name| name.to_string());
                let rule = "Left out: they are not valid. Calls go as if it were always open.";
                problems.push(problem(format!("hours {name}"), rule));
            }
        }
    }
    Ok(all)
}

fn plan_from(row: &SqliteRow) -> Result<Option<HoursPlan>, DbError> {
    fn read<T: DeserializeOwned>(text: Option<&str>) -> Option<T> {
        serde_json::from_str(text?).ok()
    }
    let (name, zone) = (text(row, "name")?, text(row, "zone")?);
    let (week, special) = (text(row, "week")?, text(row, "special")?);
    let plan = || {
        Some(HoursPlan {
            name: DisplayName::parse(name?).ok()?,
            zone: zone.map(Into::into),
            week: read(week)?,
            special: read(special)?,
        })
    };
    Ok(plan().filter(|plan| plan.check().is_ok()))
}

#[cfg(test)]
mod tests;
