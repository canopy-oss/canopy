use axum::{routing::get, Json, Router};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new().route("/health", get(health))
}

async fn health() -> Json<serde_json::Value> {
    // No state needed; stateless route merged into the AppState router.
    Json(serde_json::json!({ "status": "ok" }))
}
