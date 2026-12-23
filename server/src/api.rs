use axum::{Json, Router, routing::get};
use serde::Serialize;

pub fn router() -> Router {
    Router::new().route("/healthz", get(healthz))
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
}

/// Says that this service is up. Asterisk being down is not a reason to restart it.
async fn healthz() -> Json<Health> {
    Json(Health { status: "ok" })
}
