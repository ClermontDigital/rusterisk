//! Other systems: the connections that administrators set up for them, the extensions that they
//! are given, and the tickets with which their pages open a connection to the engine.

use std::time::{Instant, SystemTime};

use ::types::{Invalid, KeyHash, Net, limits::TICKET_TIME};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};

use super::{
    AppState, Outcome,
    admin::existing_number,
    credentials::{Asked, AskedIfNeeded},
    error::{ApiError, Detailed},
    to_the_end,
};
use crate::{
    db::{
        Caller, Change, Connection, ConnectionId, ConnectionSecret, Made, NETWORKS_PER_CONNECTION,
        NewConnection, NumberRange, Rights,
    },
    random,
    time::rfc3339,
    types::{DisplayName, ExtensionNumber},
    voicemail::NotDone,
};

#[derive(Serialize)]
pub struct ConnectionView {
    id: u32,
    name: String,
    rights: Vec<&'static str>,
    /// The extension numbers that it can give to its people, both included. Null: none.
    first_number: Option<String>,
    last_number: Option<String>,
    /// Where its requests come from. Empty: from anywhere.
    networks: Vec<String>,
    /// False after the data was restored from a copy. Then it needs a new one.
    has_secret: bool,
    /// How many extensions are its own.
    extensions: u32,
    created_at: String,
    /// To the minute. Null: never.
    last_used_at: Option<String>,
}

impl From<Connection> for ConnectionView {
    fn from(connection: Connection) -> Self {
        let range = connection.range.as_ref();
        Self {
            id: connection.id.0,
            name: connection.name.to_string(),
            rights: connection.rights.names(),
            first_number: range.map(|range| range.first().to_string()),
            last_number: range.map(|range| range.last().to_string()),
            networks: connection.networks.iter().map(Net::to_string).collect(),
            has_secret: connection.has_secret,
            extensions: connection.extensions,
            created_at: rfc3339(connection.created_at),
            last_used_at: connection.last_used_at.map(rfc3339),
        }
    }
}

pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<ConnectionView>>, ApiError> {
    let connections = state.db.connections().await?;
    let connections = connections.into_iter().map(ConnectionView::from);
    Ok(Json(connections.collect()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddConnection {
    name: String,
    rights: Vec<String>,
    first_number: Option<String>,
    last_number: Option<String>,
    #[serde(default)]
    networks: Vec<String>,
}

impl AddConnection {
    fn check(&self, secret: &ConnectionSecret) -> Result<NewConnection, Detailed> {
        let name = DisplayName::parse(&self.name);
        let name = name.map_err(|invalid| Detailed::field("name", invalid))?;
        let rights = Rights::named(self.rights.iter().map(String::as_str));
        let rights = rights.ok_or_else(|| {
            let invalid = Invalid {
                code: "invalid_rights",
                message: "Rights are `calls`, `people` and `messages`: at least one of the first \
                          two, each once, and `messages` only together with `people`.",
            };
            Detailed::field("rights", invalid)
        })?;
        let end = |field, number: &Option<String>| {
            let number = number.as_deref().map(ExtensionNumber::parse_new);
            let number = number.transpose();
            number.map_err(|invalid| Detailed::field(field, invalid))
        };
        let first = end("first_number", &self.first_number)?;
        let last = end("last_number", &self.last_number)?;
        let no_range = Invalid {
            code: "invalid_range",
            message: "A range has a first and a last number with as many digits, and the first \
                      is not the larger one.",
        };
        let range = match (first, last) {
            (None, None) => None,
            (Some(first), Some(last)) => Some(
                NumberRange::new(first, last)
                    .ok_or_else(|| Detailed::field("last_number", no_range))?,
            ),
            (Some(_), None) => return Err(Detailed::field("last_number", no_range)),
            (None, Some(_)) => return Err(Detailed::field("first_number", no_range)),
        };
        if self.networks.len() > NETWORKS_PER_CONNECTION {
            let invalid = Invalid {
                code: "too_many_networks",
                message: "A connection can name five networks at most.",
            };
            return Err(Detailed::field("networks", invalid));
        }
        // Neither the rights nor the networks can be changed later, and with `messages` the secret
        // alone would be enough to hear what people were told.
        let need_networks = Invalid {
            code: "messages_need_networks",
            message: "A connection that may hear messages names the networks that its requests \
                      come from, and none that everybody is in.",
        };
        if rights.messages && self.networks.is_empty() {
            return Err(Detailed::field("networks", need_networks));
        }
        let networks = self.networks.iter().map(|network| network.parse::<Net>());
        let networks: Result<Vec<_>, _> = networks.collect();
        let networks = networks.map_err(|invalid| Detailed::field("networks", invalid))?;
        if rights.messages && networks.iter().any(|network| network.bits == 0) {
            return Err(Detailed::field("networks", need_networks));
        }
        Ok(NewConnection {
            name,
            rights,
            range,
            networks,
            secret: secret.hash(),
        })
    }
}

/// The secret is in this answer, and nowhere else ever again.
#[derive(Serialize)]
pub struct AddedConnection {
    id: u32,
    secret: String,
}

pub async fn create(
    State(state): State<AppState>,
    asked: Asked<AddConnection>,
) -> Result<(StatusCode, Json<AddedConnection>), Detailed> {
    let secret = ConnectionSecret::generate();
    let change = Change::AddConnection(Box::new(asked.fields.check(&secret)?));
    to_the_end(async move {
        let made = asked.confirmation.save(&state, &change).await?;
        let Some(Made::Connection(id)) = made else {
            return Err(ApiError::INTERNAL.into());
        };
        let added = AddedConnection {
            id: id.0,
            secret: secret.expose().to_owned(),
        };
        Ok((StatusCode::CREATED, Json(added)))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewSecret {
    /// Somebody else may have the one before. It ends at once, and every page that came in
    /// with it has to come again.
    #[serde(default)]
    stolen: bool,
}

#[derive(Serialize)]
pub struct NewSecretView {
    secret: String,
    applied: bool,
}

pub async fn new_secret(
    State(state): State<AppState>,
    Path(id): Path<String>,
    asked: Asked<NewSecret>,
) -> Result<Json<NewSecretView>, Detailed> {
    let connection = existing_connection(&id)?;
    let secret = ConnectionSecret::generate();
    let change = Change::NewConnectionSecret {
        connection,
        secret: secret.hash(),
        stolen: asked.fields.stolen,
    };
    to_the_end(async move {
        asked.confirmation.save(&state, &change).await?;
        // The pages of its extensions are other devices now, if the one before was stolen.
        let applied = state.engine.apply().await;
        let secret = secret.expose().to_owned();
        Ok(Json(NewSecretView { secret, applied }))
    })
    .await
}

/// An ID that is no number cannot be there.
fn existing_connection(id: &str) -> Result<ConnectionId, ApiError> {
    let id = id.parse().ok().filter(|_| !id.starts_with('+'));
    id.map(ConnectionId).ok_or(ApiError::NOT_FOUND)
}

/// Takes a connection back. Its secret works no more, the pages in browsers of its extensions go,
/// and the extensions stay and belong to nobody.
pub async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> Result<Json<Outcome>, ApiError> {
    let connection = existing_connection(&id)?;
    to_the_end(async move {
        state.db.remove_connection(&caller, connection).await?;
        Ok(state.tell_engine().await)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandOver {
    /// The ID of the connection that the extension belongs to from now on. Null: to none. It has
    /// to be said: a request that says nothing takes no extension back.
    #[serde(deserialize_with = "Option::deserialize")]
    connection: Option<u32>,
}

/// Hands an extension over to a connection, or takes it back. Whoever hands it over proves again
/// who they are, because the other system can let its person call from then on.
pub async fn hand_over(
    State(state): State<AppState>,
    Path(number): Path<String>,
    asked: AskedIfNeeded<HandOver>,
) -> Result<Json<Outcome>, Detailed> {
    let change = Change::HandOver {
        extension: existing_number(&number)?,
        to: asked.fields.connection.map(ConnectionId),
    };
    to_the_end(async move {
        asked.confirmation.make_if_needed(&state, &change).await?;
        // A page in a browser may have gone with it.
        Ok(state.tell_engine().await)
    })
    .await
}

/// What a page needs to open one connection to the engine as the phone of its person.
#[derive(Serialize)]
pub struct Ticket {
    /// 256 random bits. It works once, until `expires_at`.
    ticket: String,
    expires_at: String,
    ws_url: String,
    /// What the page calls itself in `From`. It is no secret.
    device: String,
    extension: String,
    name: String,
}

/// Makes a ticket for the page in a browser of one of the connection's own extensions. The answer
/// comes only once the engine has the ticket.
pub async fn ticket(
    State(state): State<AppState>,
    caller: Caller,
    Path(number): Path<String>,
) -> Result<Json<Ticket>, ApiError> {
    let number = existing_number(&number)?;
    // Only if the route was given another rule.
    let connection = caller.who.connection().ok_or(ApiError::INTERNAL)?;
    let ws_url = state.ws_url.clone().ok_or(ApiError::NO_APP_ADDRESS)?;
    let (page, name) = state.db.page_of(&caller, &number).await?;
    let taken = state.tickets.take(&connection.0, Instant::now());
    taken.map_err(ApiError::too_many_tickets)?;
    let ticket = URL_SAFE_NO_PAD.encode(random::bytes::<32>());
    // From before the engine is asked, so that it never ends later than the engine says.
    let expires_at = SystemTime::now() + TICKET_TIME;
    let asked = state
        .engine
        .ticket(page.clone(), KeyHash::of(&ticket))
        .await;
    asked.map_err(|not_done| match not_done {
        NotDone::Unreachable | NotDone::Waits => ApiError::ENGINE_UNREACHABLE,
        NotDone::Impossible | NotDone::Failed(_) => ApiError::TICKET_REFUSED,
    })?;
    Ok(Json(Ticket {
        ticket,
        expires_at: rfc3339(expires_at),
        ws_url,
        device: page.as_str().to_owned(),
        extension: number.to_string(),
        name: name.to_string(),
    }))
}
