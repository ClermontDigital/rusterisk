//! The places with phones.

use ::types::{Net, OfficeId};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};

use super::{
    AppState, Body, Outcome,
    credentials::{Asked, Confirmation},
    error::{ApiError, Detailed},
    even_null,
    lines::{LinesOutcome, Rename, name, nets},
    to_the_end,
};
use crate::{
    db::{Caller, Change, Made, NewOffice, Office, OfficeChange, Place, are_office_networks},
    types::{AreaCode, DeviceId, Invalid},
};

#[derive(Serialize)]
pub struct OfficeView {
    id: u32,
    name: String,
    area_code: Option<&'static str>,
    /// Phones that call from there are in this office, whatever they say.
    networks: Vec<String>,
    /// Calls to the outside try them in this order.
    lines: Vec<u32>,
    /// How many say that they stand here.
    desk_phones: usize,
}

pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<OfficeView>>, ApiError> {
    let stored = state.db.stored().await?;
    let phones = stored.extensions.iter().flat_map(|it| &it.devices);
    let phones: Vec<_> = phones.filter_map(|phone| phone.office).collect();
    let view = |office: Office| {
        let lines = stored.lines.iter().filter(|line| line.office == office.id);
        OfficeView {
            id: office.id.0,
            name: office.name.to_string(),
            area_code: office.area_code.map(AreaCode::as_str),
            networks: office.networks.iter().map(Net::to_string).collect(),
            lines: lines.map(|line| line.id.0).collect(),
            desk_phones: phones.iter().filter(|id| **id == office.id).count(),
        }
    };
    Ok(Json(stored.offices.into_iter().map(view).collect()))
}

/// All of them have to be there.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddOffice {
    name: String,
    area_code: String,
    networks: Vec<String>,
}

#[derive(Serialize)]
pub struct AddedOffice {
    id: u32,
    #[serde(flatten)]
    outcome: LinesOutcome,
}

pub async fn create(
    State(state): State<AppState>,
    asked: Asked<AddOffice>,
) -> Result<(StatusCode, Json<AddedOffice>), Detailed> {
    let fields = &asked.fields;
    let change = Change::AddOffice(NewOffice {
        name: name(&fields.name)?,
        area_code: area_code(&fields.area_code)?,
        networks: networks(&fields.networks)?,
    });
    to_the_end(async move {
        let made = asked.confirmation.save(&state, &change).await?;
        let Some(Made::Office(OfficeId(id))) = made else {
            return Err(ApiError::INTERNAL.into());
        };
        let outcome = LinesOutcome::of(&state.engine).await;
        Ok((StatusCode::CREATED, Json(AddedOffice { id, outcome })))
    })
    .await
}

/// What is not there stays as it is.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeOffice {
    /// Null takes it away.
    #[serde(default, deserialize_with = "even_null")]
    area_code: Option<Option<String>>,
    networks: Option<Vec<String>>,
}

pub async fn change(
    State(state): State<AppState>,
    Path(id): Path<String>,
    asked: Asked<ChangeOffice>,
) -> Result<Json<LinesOutcome>, Detailed> {
    let fields = &asked.fields;
    if fields.area_code.is_none() && fields.networks.is_none() {
        return Err(ApiError::INVALID_FIELDS.into());
    }
    let code = |code: &Option<String>| code.as_deref().map(area_code).transpose();
    let change = Change::ChangeOffice {
        office: existing_office(&id)?,
        to: OfficeChange {
            area_code: fields.area_code.as_ref().map(code).transpose()?,
            networks: fields.networks.as_deref().map(networks).transpose()?,
        },
    };
    save(state, asked.confirmation, change).await
}

/// Nothing but the confirmation.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveOffice {}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
    asked: Asked<RemoveOffice>,
) -> Result<Json<LinesOutcome>, Detailed> {
    let change = Change::RemoveOffice(existing_office(&id)?);
    save(state, asked.confirmation, change).await
}

/// How many desk phones one request can move. More would not fit into it.
const PHONES_AT_ONCE: usize = 200;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacePhones {
    /// Null: nobody knows where they stand. So it has to be there.
    #[serde(deserialize_with = "Option::deserialize")]
    office: Option<u32>,
    phones: Vec<String>,
}

pub async fn place_desk_phones(
    State(state): State<AppState>,
    asked: Asked<PlacePhones>,
) -> Result<Json<LinesOutcome>, Detailed> {
    let phones = &asked.fields.phones;
    if !(1..=PHONES_AT_ONCE).contains(&phones.len()) {
        return Err(Detailed::field("phones", INVALID_PHONES));
    }
    let phones = phones.iter().enumerate().map(|(at, phone)| {
        let place = Place::at("phones", at);
        let phone = DeviceId::parse(phone);
        phone.map_err(|_| Detailed::from(ApiError::INVALID_DESK_PHONE).at(place))
    });
    let change = Change::PlaceDeskPhones {
        phones: phones.collect::<Result<_, _>>()?,
        office: asked.fields.office.map(OfficeId),
    };
    save(state, asked.confirmation, change).await
}

const INVALID_PHONES: Invalid = Invalid {
    code: "invalid_phones",
    message: "One request is about 1 to 200 desk phones.",
};

async fn save(
    state: AppState,
    confirmation: Confirmation,
    change: Change,
) -> Result<Json<LinesOutcome>, Detailed> {
    to_the_end(async move {
        confirmation.save(&state, &change).await?;
        Ok(Json(LinesOutcome::of(&state.engine).await))
    })
    .await
}

fn area_code(code: &str) -> Result<AreaCode, Detailed> {
    AreaCode::parse(code).map_err(|invalid| Detailed::field("area_code", invalid))
}

fn networks(networks: &[String]) -> Result<Vec<Net>, Detailed> {
    let nets = nets(networks)?;
    if are_office_networks(&nets) {
        Ok(nets)
    } else {
        Err(Detailed::field("networks", INVALID_NETWORKS))
    }
}

const INVALID_NETWORKS: Invalid = Invalid {
    code: "invalid_networks",
    message: "An office can have up to 50 networks.",
};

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
