use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};

use super::{AppState, error::ApiError};
use crate::{db::AuditEntry, time::rfc3339};

#[derive(Deserialize)]
pub struct Page {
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
    refused: bool,
    action: String,
    who: WhoView,
    address: Option<String>,
    extension: Option<String>,
    device: Option<String>,
    account: Option<String>,
    number: Option<String>,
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
            number: entry.number,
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
        "\"before\" is the ID of an entry, and \"limit\" is 1 to 100.",
    ))?;
    let limit = page.limit.unwrap_or(50);
    let (entries, more) = state.db.audit(page.before, limit).await?;
    Ok(Json(AuditView {
        entries: entries.into_iter().map(Into::into).collect(),
        more,
    }))
}
