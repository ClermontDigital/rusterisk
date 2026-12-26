//! The places with phones, and which desk phone is where.

use ::types::{
    Net, OfficeId,
    limits::{NETWORKS_PER_OFFICE, OFFICES},
};
use link::Broken;
use sqlx::{Row, SqliteConnection};

use super::{
    Action, Caller, Db, DbError, Taken,
    changes::{Changed, Made, What},
    found,
    groups::{Use, User, Uses, Why},
    lines::{Given, LineError, Place, networks_in_words, office_of_line, some_of},
    problem, text, unix_seconds,
};
use crate::types::{AreaCode, DeviceId, DisplayName};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Office {
    pub id: OfficeId,
    pub name: DisplayName,
    /// `None` if nobody has said it yet.
    pub area_code: Option<AreaCode>,
    /// Where its phones are. A phone that calls from there is in this office, whatever it says.
    pub networks: Vec<Net>,
}

/// An office as somebody asks for it.
#[derive(Debug, Clone)]
pub struct NewOffice {
    pub name: DisplayName,
    /// Its phones can call over the lines of the other offices, so somebody has to say it.
    pub area_code: AreaCode,
    pub networks: Vec<Net>,
}

/// What is `None` stays as it is.
#[derive(Debug, Clone, Default)]
pub struct OfficeChange {
    pub area_code: Option<Option<AreaCode>>,
    pub networks: Option<Vec<Net>>,
}

/// Why a change to offices cannot be made. A place in a list is counted from 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfficeError {
    Full,
    /// A site has to have one.
    Last,
    /// This one has no area code, and once there are several, each of them needs one.
    NoAreaCodeIn(OfficeId, String),
    /// No phone can be there.
    Nobody(Place),
    /// This network is not one of an office.
    OnTheInternet(Place),
    /// Some of it belongs to this office.
    NetworkTaken(Place, OfficeId, String),
    /// There is none, or it is an app.
    NoSuchDeskPhone(Place),
    PhoneTwice(Place),
}

impl From<OfficeError> for DbError {
    fn from(error: OfficeError) -> Self {
        Self::Office(error)
    }
}

impl Db {
    /// Only the name, which nobody has to confirm.
    pub async fn rename_office(
        &self,
        by: &Caller,
        id: OfficeId,
        name: &DisplayName,
    ) -> Result<(), DbError> {
        let mut change = self.begin_site_change(by).await?;
        let tx = &mut change.tx;
        let before = name_of(tx, id).await?;
        is_free(tx, name, Some(id)).await?;
        sqlx::query("UPDATE offices SET name = ? WHERE id = ?")
            .bind(name.as_str())
            .bind(id.0)
            .execute(&mut **tx)
            .await?;
        self.record_office(tx, by, Action::RenameOffice, id, &before)
            .await?;
        change.commit().await
    }

    /// Those that are valid, in the order in which they were added.
    pub async fn offices(&self) -> Result<Vec<Office>, DbError> {
        read_offices(&mut *self.pool.acquire().await?, &mut Vec::new()).await
    }
}

/// Adds one. It has no line yet, so emergency services see the number of another office when somebody
/// calls them from there.
pub(super) async fn add_office(
    connection: &mut SqliteConnection,
    given: &Given<'_>,
    new: &NewOffice,
) -> Result<Changed, DbError> {
    // Those that are not valid count as well.
    if count(connection).await? >= OFFICES {
        return Err(OfficeError::Full.into());
    }
    let others = read_offices(connection, &mut Vec::new()).await?;
    if let Some(other) = others.iter().find(|office| office.area_code.is_none()) {
        return Err(OfficeError::NoAreaCodeIn(other.id, other.name.to_string()).into());
    }
    is_free(connection, &new.name, None).await?;
    can_be_there(&new.networks, others.iter())?;
    // The clock is in it for the same reason as in the ID of a line. The journal and the record name
    // offices by it.
    let row =
        sqlx::query("UPDATE site SET last_office = max(last_office + 1, ?) RETURNING last_office")
            .bind(unix_seconds(given.now))
            .fetch_one(&mut *connection)
            .await?;
    let id = u32::try_from(row.try_get::<i64, _>("last_office")?);
    let id = OfficeId(id.map_err(|_| DbError::Corrupt("last ID of an office"))?);
    let area_code = new.area_code.as_str();
    sqlx::query("INSERT INTO offices (id, name, area_code, networks) VALUES (?, ?, ?, ?)")
        .bind(id.0)
        .bind(new.name.as_str())
        .bind(area_code)
        .bind(as_text(&new.networks))
        .execute(connection)
        .await?;
    let mut changed = Changed::of(Action::AddOffice);
    changed.note(What::AreaCode, None, Some(area_code.into()));
    let networks = networks_in_words(&new.networks, &[]);
    changed.note(What::PhoneNetworks, None, networks);
    changed.office = Some((id, new.name.to_string()));
    changed.made = Some(Made::Office(id));
    Ok(changed)
}

/// Changes what an office has, but not its name.
pub(super) async fn change_office(
    connection: &mut SqliteConnection,
    id: OfficeId,
    to: &OfficeChange,
) -> Result<Changed, DbError> {
    let offices = read_offices(connection, &mut Vec::new()).await?;
    let before = offices.iter().find(|office| office.id == id);
    let before = before.ok_or(DbError::NotFound)?;
    let area_code = to.area_code.unwrap_or(before.area_code);
    // Phones can call over the lines of another office as well.
    if area_code.is_none() && (offices.len() > 1 || has_line(connection, id).await?) {
        return Err(LineError::NoAreaCode.into());
    }
    let networks = to.networks.as_ref().unwrap_or(&before.networks);
    if to.networks.is_some() {
        can_be_there(networks, offices.iter().filter(|office| office.id != id))?;
    }
    let result = sqlx::query("UPDATE offices SET area_code = ?, networks = ? WHERE id = ?")
        .bind(area_code.map(AreaCode::as_str))
        .bind(as_text(networks))
        .bind(id.0)
        .execute(connection)
        .await?;
    found(result.rows_affected())?;
    let mut changed = Changed::of(Action::ChangeOffice);
    let word = |code: AreaCode| code.as_str().to_owned();
    changed.note(
        What::AreaCode,
        before.area_code.map(word),
        area_code.map(word),
    );
    changed.note(
        What::PhoneNetworks,
        networks_in_words(&before.networks, networks),
        networks_in_words(networks, &before.networks),
    );
    changed.office = Some((id, before.name.to_string()));
    Ok(changed)
}

/// Also one that is not valid.
pub(super) async fn remove_office(
    connection: &mut SqliteConnection,
    id: OfficeId,
) -> Result<Changed, DbError> {
    let name = name_of(connection, id).await?;
    if count(connection).await? <= 1 {
        return Err(OfficeError::Last.into());
    }
    nobody_is_in(connection, id).await?;
    sqlx::query("DELETE FROM offices WHERE id = ?")
        .bind(id.0)
        .execute(connection)
        .await?;
    let mut changed = Changed::of(Action::RemoveOffice);
    changed.office = Some((id, name));
    Ok(changed)
}

/// Says in which office these desk phones stand, or that nobody knows.
pub(super) async fn place_desk_phones(
    connection: &mut SqliteConnection,
    phones: &[DeviceId],
    to: Option<OfficeId>,
) -> Result<Changed, DbError> {
    let office = match to {
        Some(id) => Some(office_of_line(connection, id).await?),
        None => None,
    };
    let (mut moved, mut from) = (Vec::new(), Vec::new());
    for (at, phone) in phones.iter().enumerate() {
        let place = Place::at("phones", at);
        if phones.iter().take(at).any(|other| other == phone) {
            return Err(OfficeError::PhoneTwice(place).into());
        }
        let row = sqlx::query(
            "SELECT e.number, d.office, o.name FROM devices d \
             JOIN extensions e ON e.id = d.extension_id LEFT JOIN offices o ON o.id = d.office \
             WHERE d.username = ? AND d.kind = 'desk'",
        )
        .bind(phone.as_str())
        .fetch_optional(&mut *connection)
        .await?
        .ok_or(OfficeError::NoSuchDeskPhone(place))?;
        let was: Option<i64> = row.try_get("office")?;
        if was == to.map(|id| i64::from(id.0)) {
            continue;
        }
        put_in_office(connection, phone, to).await?;
        let number = String::from_utf8_lossy(row.try_get("number")?);
        moved.push(format!("{number} ({phone})"));
        let was: Option<&[u8]> = row.try_get("name")?;
        let was = was.map(|name| String::from_utf8_lossy(name).into_owned());
        if !from.contains(&was) {
            from.push(was);
        }
    }
    let mut changed = Changed::of(Action::PlaceDeskPhones);
    if moved.is_empty() {
        return Ok(changed);
    }
    changed.note(What::DeskPhones, None, Some(some_of(moved)));
    let from = match &from[..] {
        [one] => one.clone(),
        several => {
            let nothing = || What::OfficeOfPhones.if_nothing().to_owned();
            let names = several.iter().map(|it| it.clone().unwrap_or_else(nothing));
            Some(some_of(names.collect()))
        }
    };
    let name = office.as_ref().map(|office| office.name.to_string());
    changed.note(What::OfficeOfPhones, from, name);
    changed.office = office.map(|office| (office.id, office.name.to_string()));
    Ok(changed)
}

/// Where a desk phone stands that has just been added. Gives the name of the office.
pub(super) async fn stands_in(
    connection: &mut SqliteConnection,
    phone: &DeviceId,
    office: OfficeId,
) -> Result<String, DbError> {
    let office = office_of_line(connection, office).await?;
    put_in_office(connection, phone, Some(office.id)).await?;
    Ok(office.name.to_string())
}

async fn put_in_office(
    connection: &mut SqliteConnection,
    phone: &DeviceId,
    office: Option<OfficeId>,
) -> Result<(), DbError> {
    let result = sqlx::query("UPDATE devices SET office = ? WHERE username = ?")
        .bind(office.map(|id| id.0))
        .bind(phone.as_str())
        .execute(connection)
        .await?;
    found(result.rows_affected())
}

/// What the check of the site does not say, or not for the right network.
fn can_be_there<'a>(
    networks: &[Net],
    others: impl Iterator<Item = &'a Office> + Clone,
) -> Result<(), OfficeError> {
    for (at, net) in networks.iter().enumerate() {
        let place = Place::at("networks", at);
        if net.has_nobody() {
            return Err(OfficeError::Nobody(place));
        }
        // The usual mistake is the address that an office has on the internet. No phone would ever
        // be found there, and nobody would notice it before emergency services go to the wrong
        // place.
        if !net.is_private() {
            return Err(OfficeError::OnTheInternet(place));
        }
        let mut others = others.clone();
        let other = others.find(|other| other.networks.iter().any(|it| it.overlaps(net)));
        if let Some(other) = other {
            return Err(OfficeError::NetworkTaken(
                place,
                other.id,
                other.name.to_string(),
            ));
        }
    }
    Ok(())
}

/// Whoever wants to take it away has to put these somewhere else first.
async fn nobody_is_in(connection: &mut SqliteConnection, id: OfficeId) -> Result<(), DbError> {
    let lines = sqlx::query("SELECT id, name FROM lines WHERE office = ? ORDER BY place, id")
        .bind(id.0)
        .fetch_all(&mut *connection)
        .await?;
    let phones = sqlx::query(
        "SELECT DISTINCT e.number, e.name FROM extensions e \
         JOIN devices d ON d.extension_id = e.id WHERE d.office = ? \
         ORDER BY length(e.number), e.number",
    )
    .bind(id.0)
    .fetch_all(connection)
    .await?;
    let mut used = Vec::new();
    for row in &lines {
        used.push(Use {
            user: User::Line(row.try_get("id")?),
            name: String::from_utf8_lossy(row.try_get("name")?).into_owned(),
            why: Why::Office,
        });
    }
    for row in &phones {
        used.push(Use {
            user: User::Extension(String::from_utf8_lossy(row.try_get("number")?).into_owned()),
            name: String::from_utf8_lossy(row.try_get("name")?).into_owned(),
            why: Why::DeskPhone,
        });
    }
    if used.is_empty() {
        Ok(())
    } else {
        Err(DbError::InUse(Uses::of(used)))
    }
}

/// As it is stored, because an invalid one must not keep an office from being changed.
async fn name_of(connection: &mut SqliteConnection, id: OfficeId) -> Result<String, DbError> {
    let row = sqlx::query("SELECT name FROM offices WHERE id = ?")
        .bind(id.0)
        .fetch_optional(connection)
        .await?
        .ok_or(DbError::NotFound)?;
    Ok(String::from_utf8_lossy(row.try_get("name")?).into_owned())
}

/// Whether no other office has this name.
async fn is_free(
    connection: &mut SqliteConnection,
    name: &DisplayName,
    except: Option<OfficeId>,
) -> Result<(), DbError> {
    let other = sqlx::query("SELECT 1 FROM offices WHERE name = ? AND id IS NOT ?")
        .bind(name.as_str())
        .bind(except.map(|id| id.0))
        .fetch_optional(connection)
        .await?;
    match other {
        Some(_) => Err(DbError::Taken(Taken::OfficeName)),
        None => Ok(()),
    }
}

async fn count(connection: &mut SqliteConnection) -> Result<usize, DbError> {
    let row = sqlx::query("SELECT count(*) FROM offices");
    let offices: i64 = row.fetch_one(connection).await?.try_get(0)?;
    Ok(usize::try_from(offices).unwrap_or(usize::MAX))
}

async fn has_line(connection: &mut SqliteConnection, id: OfficeId) -> Result<bool, DbError> {
    let line = sqlx::query("SELECT 1 FROM lines WHERE office = ?")
        .bind(id.0)
        .fetch_optional(connection)
        .await?;
    Ok(line.is_some())
}

fn as_text(networks: &[Net]) -> String {
    let networks: Vec<_> = networks.iter().map(Net::to_string).collect();
    networks.join(" ")
}

/// Whether an office can have so many.
pub fn are_office_networks(networks: &[Net]) -> bool {
    networks.len() <= NETWORKS_PER_OFFICE
}

/// One that is not valid is not there for anybody who wants to change it.
pub(super) async fn office(
    connection: &mut SqliteConnection,
    id: OfficeId,
) -> Result<Office, DbError> {
    let offices = read_offices(connection, &mut Vec::new()).await?;
    let mut offices = offices.into_iter();
    offices
        .find(|office| office.id == id)
        .ok_or(DbError::NotFound)
}

/// Those that are valid. The others go to `unusable`.
pub(super) async fn read_offices(
    connection: &mut SqliteConnection,
    unusable: &mut Vec<Broken>,
) -> Result<Vec<Office>, DbError> {
    let rows = sqlx::query("SELECT id, name, area_code, networks FROM offices ORDER BY id")
        .fetch_all(connection)
        .await?;
    let mut offices = Vec::new();
    for row in &rows {
        let id: i64 = row.try_get("id")?;
        let mut broken = |rule| unusable.push(problem(format!("office {id}"), rule));
        let Ok(id) = u32::try_from(id) else {
            broken("Its ID is not valid.");
            continue;
        };
        let Ok(name) = DisplayName::parse(text(row, "name")?.unwrap_or_default()) else {
            broken("Its name is not valid.");
            continue;
        };
        let area_code = text(row, "area_code")?.map(AreaCode::parse).transpose();
        let Ok(area_code) = area_code else {
            broken("Its area code is not valid.");
            continue;
        };
        let networks = text(row, "networks")?.unwrap_or_default();
        let networks = networks.split_ascii_whitespace().map(str::parse).collect();
        let Ok(networks) = networks else {
            broken("Its list of networks is not valid.");
            continue;
        };
        offices.push(Office {
            id: OfficeId(id),
            name,
            area_code,
            networks,
        });
    }
    Ok(offices)
}

#[cfg(test)]
mod tests;
