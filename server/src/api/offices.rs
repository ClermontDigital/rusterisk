//! The places with phones.

use ::types::OfficeId;
use axum::{
    Json,
    extract::{Path, State},
};
use serde::{Deserialize, Serialize};

use super::{
    AppState,
    credentials::Asked,
    error::{ApiError, Detailed},
    to_the_end,
};
use crate::{
    db::{Change, Office},
    engine::Engine,
    types::AreaCode,
};

#[derive(Serialize)]
pub struct OfficeView {
    id: u32,
    name: String,
    area_code: Option<&'static str>,
}

impl From<Office> for OfficeView {
    fn from(office: Office) -> Self {
        Self {
            id: office.id.0,
            name: office.name.to_string(),
            area_code: office.area_code.map(AreaCode::as_str),
        }
    }
}

pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<OfficeView>>, ApiError> {
    let offices = state.db.offices().await?;
    Ok(Json(offices.into_iter().map(Into::into).collect()))
}

/// The answer to a change that is about lines.
#[derive(Serialize)]
pub struct LinesOutcome {
    applied: bool,
    /// Null while nobody knows.
    lines: Option<&'static str>,
}

impl LinesOutcome {
    async fn of(engine: &Engine) -> Self {
        Self {
            applied: engine.apply().await,
            lines: engine.uses_lines().map(|yes| match yes {
                true => "used",
                false => "not_used_yet",
            }),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfficeFields {
    /// Null takes it away, so it has to be there.
    #[serde(deserialize_with = "Option::deserialize")]
    area_code: Option<String>,
}

pub async fn change(
    State(state): State<AppState>,
    Path(id): Path<String>,
    asked: Asked<OfficeFields>,
) -> Result<Json<LinesOutcome>, Detailed> {
    let id = id.parse().map_err(|_| ApiError::NOT_FOUND)?;
    let area_code = asked.fields.area_code.as_deref();
    let area_code = area_code.map(AreaCode::parse).transpose();
    let change = Change::AreaCode {
        office: OfficeId(id),
        to: area_code.map_err(|invalid| Detailed::field("area_code", invalid))?,
    };
    to_the_end(async move {
        asked.confirmation.save(&state, &change).await?;
        Ok(Json(LinesOutcome::of(&state.engine).await))
    })
    .await
}
