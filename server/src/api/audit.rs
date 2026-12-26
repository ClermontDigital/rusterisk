use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{AppState, error::ApiError};
use crate::{
    db::{AuditEntry, Counted, Only},
    time::rfc3339,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    only: Option<Only>,
    before: Option<i64>,
    limit: Option<u32>,
}

#[derive(Serialize)]
pub struct AuditView {
    entries: Vec<EntryView>,
    more: bool,
}

#[derive(Serialize)]
struct EntryView {
    id: i64,
    at: String,
    clock_wrong: bool,
    refused: bool,
    action: String,
    who: WhoView,
    address: Option<String>,
    extension: Option<String>,
    device: Option<String>,
    account: Option<String>,
    /// The name that it had then.
    office: Option<String>,
    office_id: Option<i64>,
    /// The name that it had before this.
    group: Option<String>,
    group_id: Option<i64>,
    /// The same for hours.
    hours: Option<String>,
    hours_id: Option<i64>,
    /// The same for a line to the outside.
    line: Option<String>,
    line_id: Option<i64>,
    /// Null unless this is a confirmed change.
    changes: Option<Value>,
    /// Numbers of ours in the public network: five at most, and how many more.
    numbers: Option<String>,
    /// An emergency number.
    number: Option<String>,
    /// Null if this is not about a call to emergency services, or if the server cannot read it.
    call: Option<CallView>,
}

#[derive(Serialize)]
struct CallView {
    /// The entry can be from later. Null if nobody knows.
    at: Option<String>,
    more: u32,
    more_tried: u32,
    /// Not a part of `more`, and it can be the larger one.
    more_connected: u32,
}

#[derive(Serialize)]
struct WhoView {
    kind: String,
    name: Option<String>,
}

impl From<AuditEntry> for EntryView {
    fn from(entry: AuditEntry) -> Self {
        Self {
            id: entry.id,
            at: rfc3339(entry.at),
            clock_wrong: entry.clock_wrong,
            refused: entry.refused,
            action: entry.action,
            who: WhoView {
                kind: entry.who_kind,
                name: entry.who_name,
            },
            address: entry.address,
            extension: entry.extension,
            device: entry.device,
            account: entry.account,
            office: entry.office,
            office_id: entry.office_id,
            group: entry.group,
            group_id: entry.group_id,
            hours: entry.hours,
            hours_id: entry.hours_id,
            line: entry.line,
            line_id: entry.line_id,
            changes: entry.changes,
            numbers: entry.numbers,
            number: entry.number,
            call: entry.counted.map(CallView::from),
        }
    }
}

impl From<Counted> for CallView {
    fn from(call: Counted) -> Self {
        Self {
            at: call.at.map(rfc3339),
            more: call.more,
            more_tried: call.more_tried,
            more_connected: call.more_connected,
        }
    }
}

pub async fn list(
    State(state): State<AppState>,
    page: Result<Query<Page>, QueryRejection>,
) -> Result<Json<AuditView>, ApiError> {
    let page = page.ok().map(|Query(page)| page);
    let page = page.filter(|page| page.limit.is_none_or(|limit| (1..=100).contains(&limit)));
    let page = page.ok_or(ApiError::new(
        StatusCode::BAD_REQUEST,
        "invalid_query",
        "\"before\" is the ID of an entry, \"limit\" is 1 to 100, and \"only\" is \"emergencies\".",
    ))?;
    let limit = page.limit.unwrap_or(50);
    let (entries, more) = state.db.audit(page.only, page.before, limit).await?;
    Ok(Json(AuditView {
        entries: entries.into_iter().map(Into::into).collect(),
        more,
    }))
}
