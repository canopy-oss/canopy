use crate::state::AppState;
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
    routing::get,
};
use canopy_plugin_package::validate_path;
use tokio_util::io::ReaderStream;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(host))
        .route("/_canopy/host.js", get(host_script))
        .route("/api/runtime/root", get(root))
        .route("/plugins/{name}/{version}/", get(shell))
        .route("/plugins/{name}/{version}/files/{*path}", get(file))
}

fn response(content_type: &str, cache: &str, body: impl Into<Body>) -> Response {
    let mut response = Response::new(body.into());
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(content_type).unwrap(),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_str(cache).unwrap());
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

async fn host() -> Response {
    let mut response = response(
        "text/html; charset=utf-8",
        "no-store",
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><link rel="icon" href="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg'/%3E"><title>Canopy</title></head><body><div id="plugin-host">Loading plugin…</div><script src="/_canopy/host.js"></script></body></html>"#,
    );
    response.headers_mut().insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'none'; script-src 'self'; connect-src 'self'; frame-src 'self'; img-src data:; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"));
    response
}

async fn host_script() -> Response {
    response(
        "text/javascript; charset=utf-8",
        "no-cache",
        include_str!("../../static/host.js"),
    )
}

async fn root(State(state): State<AppState>) -> Response {
    let plugin = &state.plugin.record;
    let mut response = Json(serde_json::json!({
        "name": plugin.config.name, "version": plugin.config.version, "digest": plugin.digest,
        "entrypoint": format!("/plugins/{}/{}/", plugin.config.name, plugin.config.version)
    }))
    .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
}
use axum::response::IntoResponse;

fn find(state: &AppState, name: &str, version: &str) -> Result<(), StatusCode> {
    let config = &state.plugin.record.config;
    if config.name == name && config.version == version {
        Ok(())
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}

async fn shell(
    State(state): State<AppState>,
    Path((name, version)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    find(&state, &name, &version)?;
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .ok_or(StatusCode::BAD_REQUEST)?;
    // Never interpolate unchecked request headers into CSP source expressions.
    if host.is_empty()
        || !host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".:-[]".contains(&byte))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    // Explicit schemes work for opaque frames in WebKit and behind TLS proxies.
    // Both sources remain restricted to this host and this version's asset directory.
    let prefix = &state.plugin.record.config.asset_base_path;
    let asset_source = format!("http://{host}{prefix}/ https://{host}{prefix}/");
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let module = format!("{prefix}/{}", state.plugin.record.config.entrypoint.module);
    let config = serde_json::to_string(&serde_json::json!({"module": module}))
        .unwrap()
        .replace('<', "\\u003c");
    let html = format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><link rel="icon" href="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg'/%3E"><title>Canopy plugin</title></head><body style="margin:0"><div id="main"></div><script type="application/json" id="canopy-config">{config}</script><script nonce="{nonce}">{bridge}</script></body></html>"#,
        bridge = include_str!("../../static/bridge.js")
    );
    let policy = format!(
        "sandbox allow-scripts; default-src 'none'; script-src 'nonce-{nonce}' {asset_source} 'wasm-unsafe-eval'; connect-src {asset_source}; style-src {asset_source} 'unsafe-inline'; img-src {asset_source} data: blob:; font-src {asset_source} data:; media-src {asset_source}; frame-src 'none'; worker-src 'none'; frame-ancestors 'self'; base-uri 'none'; form-action 'none'"
    );
    let mut response = response("text/html; charset=utf-8", "no-store", html);
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_str(&policy).map_err(|_| StatusCode::BAD_REQUEST)?,
    );
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    Ok(response)
}

async fn file(
    State(state): State<AppState>,
    Path((name, version, path)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    find(&state, &name, &version)?;
    validate_path(&path).map_err(|_| StatusCode::NOT_FOUND)?;
    let record = state
        .plugin
        .record
        .files
        .get(&path)
        .ok_or(StatusCode::NOT_FOUND)?;
    let etag = format!("\"{}\"", record.digest);
    let matches = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(',')
                .any(|value| value.trim().trim_start_matches("W/") == etag || value.trim() == "*")
        });
    let mut response = if matches {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        response
    } else {
        let file = tokio::fs::File::open(state.plugin.directory.join("files").join(&path))
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let mime = mime_guess::from_path(&path)
            .first_or_octet_stream()
            .to_string();
        let mut response = response(
            &mime,
            "public, max-age=31536000, immutable",
            Body::from_stream(ReaderStream::new(file)),
        );
        response.headers_mut().insert(
            header::CONTENT_LENGTH,
            HeaderValue::from_str(&record.size.to_string()).unwrap(),
        );
        response
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    response
        .headers_mut()
        .insert(header::ETAG, HeaderValue::from_str(&etag).unwrap());
    response.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    // Uploaded HTML/SVG must not obtain the host origin when navigated to directly.
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox; default-src 'none'"),
    );
    Ok(response)
}
