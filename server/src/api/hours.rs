//! When somebody is there, so that calls to a number can go somewhere else at all other times.

use std::time::SystemTime;

use ::types::ScheduleId;
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::{
    AppState, Body, Outcome,
    error::{ApiError, Detailed},
    to_the_end,
};
use crate::{
    db::{Caller, Hours, HoursPlan, NamedDay, WeekOpening},
    types::DisplayName,
};

#[derive(Serialize)]
pub struct HoursList {
    /// The time zone of the site, which counts for all that name none.
    zone: String,
    items: Vec<HoursView>,
}

#[derive(Serialize)]
struct HoursView {
    id: u32,
    name: String,
    zone: Option<String>,
    week: Vec<WeekOpening>,
    special: Vec<NamedDay>,
    /// Whoever changes them sends this back, so that the server knows what they have read.
    version: String,
    /// At this moment, as the engine sees it.
    is_open: bool,
}

impl HoursView {
    fn of(hours: Hours, site: &str, now: Timestamp) -> Self {
        let is_open = hours.plan.schedule(hours.id, site).is_open(now);
        let version = hours.plan.version();
        let HoursPlan {
            name,
            zone,
            week,
            special,
        } = hours.plan;
        Self {
            id: hours.id.0,
            name: name.to_string(),
            zone: zone.map(Into::into),
            week,
            special,
            version,
            is_open,
        }
    }
}

pub async fn list(State(state): State<AppState>) -> Result<Json<HoursList>, ApiError> {
    let stored = state.db.stored().await?;
    let zone = state.engine.zone();
    let now = Timestamp::try_from(SystemTime::now()).unwrap_or(Timestamp::UNIX_EPOCH);
    let hours = stored.hours.into_iter();
    let items = hours.map(|it| HoursView::of(it, zone, now)).collect();
    Ok(Json(HoursList {
        zone: zone.to_owned(),
        items,
    }))
}

/// Every field has to be there, so that nobody forgets one unseen.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoursFields {
    name: String,
    #[serde(deserialize_with = "Option::deserialize")]
    zone: Option<String>,
    week: Vec<WeekOpening>,
    special: Vec<NamedDay>,
}

impl HoursFields {
    fn plan(self) -> Result<HoursPlan, Detailed> {
        let name = DisplayName::parse(&self.name);
        Ok(HoursPlan {
            name: name.map_err(|invalid| Detailed::field("name", invalid))?,
            zone: self.zone.map(Into::into),
            week: self.week,
            special: self.special,
        })
    }
}

/// The same, with the version that was read. A change takes the place of everything, so one that
/// was made from an older reading would put back what somebody else has changed since.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoursChange {
    name: String,
    #[serde(deserialize_with = "Option::deserialize")]
    zone: Option<String>,
    week: Vec<WeekOpening>,
    special: Vec<NamedDay>,
    version: String,
}

impl HoursChange {
    fn split(self) -> (HoursFields, String) {
        let Self {
            name,
            zone,
            week,
            special,
            version,
        } = self;
        let fields = HoursFields {
            name,
            zone,
            week,
            special,
        };
        (fields, version)
    }
}

/// The version is the one to send with the next change.
#[derive(Serialize)]
pub struct ChangedHours {
    applied: bool,
    version: String,
}

#[derive(Serialize)]
pub struct CreatedHours {
    id: u32,
    applied: bool,
}

pub async fn create(
    State(state): State<AppState>,
    caller: Caller,
    Body(body): Body<HoursFields>,
) -> Result<(StatusCode, Json<CreatedHours>), Detailed> {
    let plan = body.plan()?;
    to_the_end(async move {
        let id = state.db.create_hours(&caller, &plan).await?;
        let created = CreatedHours {
            id: id.0,
            applied: applied(&state, &plan).await,
        };
        Ok((StatusCode::CREATED, Json(created)))
    })
    .await
}

pub async fn change(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    Body(body): Body<HoursChange>,
) -> Result<Json<ChangedHours>, Detailed> {
    let id = existing_hours(&id)?;
    let (fields, read) = body.split();
    let plan = fields.plan()?;
    to_the_end(async move {
        state.db.change_hours(&caller, id, (&plan, &read)).await?;
        let applied = applied(&state, &plan).await;
        let version = plan.version();
        Ok(Json(ChangedHours { applied, version }))
    })
    .await
}

pub async fn delete(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> Result<Json<Outcome>, Detailed> {
    let id = existing_hours(&id)?;
    to_the_end(async move {
        state.db.delete_hours(&caller, id).await?;
        Ok(state.tell_engine().await)
    })
    .await
}

/// Whether the engine uses them.
async fn applied(state: &AppState, plan: &HoursPlan) -> bool {
    state
        .engine
        .apply_with(&[format!("hours {}", plan.name)])
        .await
}

/// One that is no number cannot exist, so it is not found.
fn existing_hours(id: &str) -> Result<ScheduleId, ApiError> {
    id.parse().map(ScheduleId).map_err(|_| ApiError::NOT_FOUND)
}

/// The texts of the errors are fixed, and the limits are somewhere else.
#[cfg(test)]
mod tests {
    use ::types::limits::{OPENINGS_PER_DAY, OPENINGS_PER_WEEK, SPECIAL_DAYS};

    use super::*;

    #[test]
    fn what_is_said_about_the_limits_is_right() {
        let says = |error: ApiError, words: String| {
            assert!(format!("{error:?}").contains(&words), "{words}");
        };
        says(
            ApiError::TOO_MANY_OPENINGS,
            format!("{OPENINGS_PER_DAY} openings at most"),
        );
        says(
            ApiError::TOO_MANY_DAYS,
            format!("{SPECIAL_DAYS} days at most"),
        );
        // A week has seven days, so the limit for a week is never reached first.
        assert_eq!(OPENINGS_PER_WEEK, 7 * OPENINGS_PER_DAY);
    }
}
