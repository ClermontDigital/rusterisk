//! The places with phones.

use ::types::OfficeId;
use link::Broken;
use sqlx::{Row, SqliteConnection};

use super::{Action, Caller, Db, DbError, Taken, problem, text};
use crate::types::{AreaCode, DisplayName};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Office {
    pub id: OfficeId,
    pub name: DisplayName,
    /// `None` if nobody has said it yet.
    pub area_code: Option<AreaCode>,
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
        // As it is stored, because one that is not valid is a reason to choose another one.
        let row = sqlx::query("SELECT name FROM offices WHERE id = ?")
            .bind(id.0)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or(DbError::NotFound)?;
        let before = String::from_utf8_lossy(row.try_get("name")?).into_owned();
        let other = sqlx::query("SELECT 1 FROM offices WHERE name = ? AND id <> ?")
            .bind(name.as_str())
            .bind(id.0)
            .fetch_optional(&mut **tx)
            .await?;
        if other.is_some() {
            return Err(DbError::Taken(Taken::OfficeName));
        }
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
    let rows = sqlx::query("SELECT id, name, area_code FROM offices ORDER BY id")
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
        offices.push(Office {
            id: OfficeId(id),
            name,
            area_code,
        });
    }
    Ok(offices)
}
