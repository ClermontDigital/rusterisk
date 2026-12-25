//! The places with phones.

use ::types::OfficeId;
use axum::{
    Json,
    extract::{Path, State},
};
use serde::{Deserialize, Serialize};

use super::{
    AppState, Body, Outcome,
    credentials::Asked,
    error::{ApiError, Detailed},
    lines::{LinesOutcome, Rename, name},
    to_the_end,
};
use crate::{
    db::{Caller, Change, Office},
    types::AreaCode,
};

#[derive(Serialize)]
pub struct OfficeView {
    id: u32,
    name: String,
    area_code: Option<&'static str>,
    /// Calls to the outside try them in this order.
    lines: Vec<u32>,
}

pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<OfficeView>>, ApiError> {
    let stored = state.db.stored().await?;
    let view = |office: Office| {
        let lines = stored.lines.iter().filter(|line| line.office == office.id);
        OfficeView {
            id: office.id.0,
            name: office.name.to_string(),
            area_code: office.area_code.map(AreaCode::as_str),
            lines: lines.map(|line| line.id.0).collect(),
        }
    };
    Ok(Json(stored.offices.into_iter().map(view).collect()))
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
    let id = existing_office(&id)?;
    let area_code = asked.fields.area_code.as_deref();
    let area_code = area_code.map(AreaCode::parse).transpose();
    let change = Change::AreaCode {
        office: id,
        to: area_code.map_err(|invalid| Detailed::field("area_code", invalid))?,
    };
    to_the_end(async move {
        asked.confirmation.save(&state, &change).await?;
        Ok(Json(LinesOutcome::of(&state.engine).await))
    })
    .await
}

pub async fn rename(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    Body(body): Body<Rename>,
) -> Result<Json<Outcome>, Detailed> {
    let id = existing_office(&id)?;
    let name = name(&body.name)?;
    to_the_end(async move {
        state.db.rename_office(&caller, id, &name).await?;
        Ok(state.tell_engine().await)
    })
    .await
}

/// One that is no number cannot exist, so it is not found.
fn existing_office(id: &str) -> Result<OfficeId, ApiError> {
    id.parse().map(OfficeId).map_err(|_| ApiError::NOT_FOUND)
}
