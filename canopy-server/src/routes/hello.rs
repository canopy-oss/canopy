use axum::{
    extract::{Path, State},
    routing::get,
    Json, Router,
};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new().route("/hello/{name}", get(greet)).route("/hello", get(greet_default))
}

async fn greet_default(State(_state): State<AppState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "message": "hello, world" }))
}

async fn greet(State(_state): State<AppState>, Path(name): Path<String>) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "message": format!("hello, {name}") }))
}
