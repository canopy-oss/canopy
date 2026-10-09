use crate::state::AppState;
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use canopy_plugin_package::validate_path;
use tokio_util::io::ReaderStream;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/runtime/root", get(root))
        .route("/plugins/{name}/{version}/", get(serve_file))
        .route("/plugins/{name}/{version}/files/{*path}", get(serve_file))
}

#[derive(serde::Deserialize)]
struct PluginPath {
    name: String,
    version: String,
    path: Option<String>,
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

fn find(state: &AppState, name: &str, version: &str) -> Result<(), StatusCode> {
    let config = &state.plugin.record.config;
    if config.name == name && config.version == version {
        Ok(())
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}

fn document_policy(state: &AppState, headers: &HeaderMap) -> Result<HeaderValue, StatusCode> {
    let prefix = &state.plugin.record.config.asset_base_path;
    let asset_source = if let Some(origin) = &state.public_origin {
        format!("{origin}{prefix}/")
    } else {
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
        format!("http://{host}{prefix}/ https://{host}{prefix}/")
    };
    // The plugin owns its HTML and bootstrap, including any inline scripts.
    let policy = format!(
        "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline' {asset_source} 'wasm-unsafe-eval'; connect-src {asset_source}; style-src {asset_source} 'unsafe-inline'; img-src {asset_source} data: blob:; font-src {asset_source} data:; media-src {asset_source}; frame-src 'none'; worker-src 'none'; frame-ancestors 'self'; base-uri 'none'; form-action 'none'"
    );
    HeaderValue::from_str(&policy).map_err(|_| StatusCode::BAD_REQUEST)
}

async fn serve_file(
    State(state): State<AppState>,
    Path(PluginPath {
        name,
        version,
        path,
    }): Path<PluginPath>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    find(&state, &name, &version)?;
    // Both routes serve packaged files. Only the page route enables execution.
    let document = path.is_none();
    let path = path.as_deref().unwrap_or("index.html");
    let cache = if document {
        "no-store"
    } else {
        "public, max-age=31536000, immutable"
    };
    let policy = if document {
        document_policy(&state, &headers)?
    } else {
        HeaderValue::from_static("sandbox; default-src 'none'")
    };
    validate_path(path).map_err(|_| StatusCode::NOT_FOUND)?;
    let record = state
        .plugin
        .record
        .files
        .get(path)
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
        let file = tokio::fs::File::open(state.plugin.directory.join("files").join(path))
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let mime = mime_guess::from_path(path)
            .first_or_octet_stream()
            .to_string();
        let mut response = Response::new(Body::from_stream(ReaderStream::new(file)));
        response
            .headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_str(&mime).unwrap());
        response.headers_mut().insert(
            header::CONTENT_LENGTH,
            HeaderValue::from_str(&record.size.to_string()).unwrap(),
        );
        response
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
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
    response
        .headers_mut()
        .insert(header::CONTENT_SECURITY_POLICY, policy);
    if document {
        response.headers_mut().insert(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        );
    }
    Ok(response)
}
