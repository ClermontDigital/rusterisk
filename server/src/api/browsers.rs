//! Calls in a browser: who can call with a page, and where such pages are from.

use ::types::Origin;
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};

use super::{
    AppState, Outcome,
    admin::existing_number,
    credentials::{Asked, AskedIfNeeded, NoFields},
    error::{ApiError, Detailed},
    to_the_end,
};
use crate::{
    db::{Caller, Change, Newcomer, PageAddress},
    time::rfc3339,
    types::new_device_id,
};

/// Lets the person of this extension call with a page in a browser. Whoever can already keeps the
/// page that they have, and nothing changes.
pub async fn allow(
    State(state): State<AppState>,
    Path(number): Path<String>,
    asked: AskedIfNeeded<NoFields>,
) -> Result<Json<Outcome>, Detailed> {
    let number = existing_number(&number)?;
    to_the_end(async move {
        let new = Newcomer::Browser {
            number: number.clone(),
            username: new_device_id(),
        };
        asked.confirmation.let_in(&state, new).await?;
        Ok(state.tell_engine_of(&number).await)
    })
    .await
}

/// Ends that. The engine closes the connection of the page and ends its calls. It is no mistake
/// if there was none.
pub async fn end(
    State(state): State<AppState>,
    caller: Caller,
    Path(number): Path<String>,
) -> Result<Json<Outcome>, ApiError> {
    let number = existing_number(&number)?;
    to_the_end(async move {
        state.db.end_browser(&caller, &number).await?;
        Ok(state.tell_engine().await)
    })
    .await
}

#[derive(Serialize)]
pub struct OriginView {
    origin: String,
    created_at: String,
}

impl From<PageAddress> for OriginView {
    fn from(address: PageAddress) -> Self {
        Self {
            origin: address.origin.to_string(),
            created_at: rfc3339(address.created_at),
        }
    }
}

/// Where pages that can be phones are from.
pub async fn origins(State(state): State<AppState>) -> Result<Json<Vec<OriginView>>, ApiError> {
    let origins = state.db.origins().await?;
    Ok(Json(origins.into_iter().map(OriginView::from).collect()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OneOrigin {
    origin: String,
}

pub async fn add_origin(
    State(state): State<AppState>,
    asked: Asked<OneOrigin>,
) -> Result<(StatusCode, Json<Outcome>), Detailed> {
    let origin = Origin::parse(&asked.fields.origin);
    let origin = origin.map_err(|invalid| Detailed::field("origin", invalid))?;
    let change = Change::AddOrigin(origin);
    to_the_end(async move {
        asked.confirmation.save(&state, &change).await?;
        Ok((StatusCode::CREATED, state.tell_engine().await))
    })
    .await
}

/// The address is in the body, like everything that is confirmed.
pub async fn remove_origin(
    State(state): State<AppState>,
    asked: Asked<OneOrigin>,
) -> Result<Json<Outcome>, Detailed> {
    // One that breaks the rules cannot be there.
    let origin = Origin::parse(&asked.fields.origin).map_err(|_| ApiError::NOT_FOUND)?;
    let change = Change::RemoveOrigin(origin);
    to_the_end(async move {
        asked.confirmation.save(&state, &change).await?;
        Ok(state.tell_engine().await)
    })
    .await
}
