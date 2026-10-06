//! HTTP surface for loaded plugins:
//!
//! - `GET  /_plugins`                     — list loaded plugins
//! - `GET  /_plugins/{name}`              — HTML shell (injects `window.__CANOPY_PLUGIN__`)
//! - `GET  /_plugins/{name}/{file}`       — `client.js` / `client_bg.wasm`
//! - `POST /_plugins/{name}/invoke`       — one-shot operation execution

use std::sync::Arc;

use axum::extract::Path;
use axum::http::{StatusCode, header};
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;

use crate::plugin::runtime::Invocation;
use crate::plugin::{runtime, Plugin};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/_plugins", get(list_plugins))
        .route("/_plugins/{name}", get(plugin_page))
        .route("/_plugins/{name}/{file}", get(plugin_file))
        .route(
            "/_plugins/{name}/invoke",
            axum::routing::post(invoke),
        )
}

/// `GET /_plugins`
async fn list_plugins(state: axum::extract::State<AppState>) -> Json<serde_json::Value> {
    let plugins: Vec<serde_json::Value> = state
        .plugins
        .all()
        .iter()
        .map(|p| {
            let operations: Vec<&str> = p
                .manifest
                .get("operations")
                .and_then(|o| o.as_array())
                .map(|ops| {
                    ops.iter()
                        .filter_map(|op| op.get("name").and_then(|n| n.as_str()))
                        .collect()
                })
                .unwrap_or_default();
            serde_json::json!({
                "name": p.name,
                "description": p.manifest.get("description").and_then(|d| d.as_str()).unwrap_or(""),
                "operations": operations,
            })
        })
        .collect();
    Json(serde_json::json!({ "plugins": plugins }))
}

/// `GET /_plugins/{name}` — the HTML shell the browser loads.
async fn plugin_page(
    state: axum::extract::State<AppState>,
    Path(name): Path<String>,
) -> Result<Response, (StatusCode, String)> {
    find(&state, &name)?;
    let html = format!(
        r#"<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <title>{name}</title>
    <style>
      body {{ margin: 0; }}
    </style>
  </head>
  <body>
    <div id="main"></div>
    <script>window.__CANOPY_PLUGIN__ = {{ "name": "{name}", "invoke": "/_plugins/{name}/invoke" }};</script>
    <script type="module" src="/_plugins/{name}/client.js"></script>
  </body>
</html>
"#,
        name = name,
    );
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .body(axum::body::Body::from(html))
        .unwrap())
}

/// `GET /_plugins/{name}/{file}`
async fn plugin_file(
    state: axum::extract::State<AppState>,
    Path((name, file)): Path<(String, String)>,
) -> Result<Response, (StatusCode, String)> {
    let plugin: Arc<Plugin> = find(&state, &name)?;
    match file.as_str() {
        "client.js" => {
            let bytes = plugin.client_js.clone();
            Ok(Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/javascript")
                .body(axum::body::Body::from(bytes))
                .unwrap())
        }
        "client_bg.wasm" => {
            let bytes = plugin.client_bg_wasm.clone();
            Ok(Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/wasm")
                .body(axum::body::Body::from(bytes))
                .unwrap())
        }
        other => Err((StatusCode::NOT_FOUND, format!("unknown client file '{other}'"))),
    }
}

#[derive(Deserialize)]
struct InvokeBody {
    operation: String,
    #[serde(default = "default_args")]
    args: serde_json::Value,
}

fn default_args() -> serde_json::Value {
    serde_json::Value::Object(serde_json::Map::new())
}

/// `POST /_plugins/{name}/invoke`
async fn invoke(
    state: axum::extract::State<AppState>,
    Path(name): Path<String>,
    Json(body): Json<InvokeBody>,
) -> Result<Response, (StatusCode, String)> {
    let plugin = find(&state, &name)?;
    let invocation = Invocation {
        tenant_id: "default".to_string(),
        actor: "anonymous".to_string(),
        capabilities: plugin.declared_capabilities(),
    };
    let args = if body.args.is_object() {
        body.args
    } else {
        serde_json::Value::Object(serde_json::Map::new())
    };
    let envelope = runtime::invoke(&plugin, &invocation, &body.operation, &args)
        .await
        .unwrap_or_else(|e| {
            serde_json::json!({ "error": { "code": "internal", "message": e.to_string() } })
                .to_string()
        });
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(envelope))
        .unwrap())
}

fn find<'a>(
    state: &'a AppState,
    name: &str,
) -> Result<Arc<Plugin>, (StatusCode, String)> {
    state.plugins.get(name).ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            format!("plugin '{name}' not found"),
        )
    })
}
