#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PluginPath {
    pub name: String,
    pub version: String,
    pub path: Option<String>,
}

#[cfg(feature = "server")]
use axum::{
    Router,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::Response,
    routing::get,
};
#[cfg(feature = "server")]
use canopy_services::plugin::{AssetRequest, PluginService, PluginServiceError};
#[cfg(feature = "server")]
use std::sync::Arc;
#[cfg(feature = "server")]
use tokio_util::io::ReaderStream;

#[cfg(feature = "server")]
pub fn router(service: Arc<PluginService>) -> Router {
    Router::new()
        .route("/plugins/{name}/{version}/", get(file))
        .route("/plugins/{name}/{version}/files/{*path}", get(file))
        .with_state(service)
}

#[cfg(feature = "server")]
async fn file(
    State(service): State<Arc<PluginService>>,
    Path(path): Path<PluginPath>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    let asset = service
        .file(AssetRequest {
            name: &path.name,
            version: &path.version,
            path: path.path.as_deref(),
            host: headers
                .get(header::HOST)
                .and_then(|value| value.to_str().ok()),
            if_none_match: headers
                .get(header::IF_NONE_MATCH)
                .and_then(|value| value.to_str().ok()),
        })
        .await
        .map_err(|error| match error {
            PluginServiceError::NotFound => StatusCode::NOT_FOUND,
            PluginServiceError::InvalidHost => StatusCode::BAD_REQUEST,
            PluginServiceError::Repository(error) => {
                tracing::error!(%error, "failed to read plugin asset");
                StatusCode::INTERNAL_SERVER_ERROR
            }
        })?;
    let mut response = Response::builder()
        .header(header::CACHE_CONTROL, asset.cache_control)
        .header(header::ETAG, asset.etag)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(
            header::CONTENT_SECURITY_POLICY,
            asset.content_security_policy,
        );
    if asset.document {
        response = response.header(header::REFERRER_POLICY, "no-referrer");
    }
    let response = if let Some(reader) = asset.body {
        response
            .header(header::CONTENT_TYPE, asset.content_type)
            .header(header::CONTENT_LENGTH, asset.size)
            .body(Body::from_stream(ReaderStream::new(reader)))
    } else {
        response
            .status(StatusCode::NOT_MODIFIED)
            .body(Body::empty())
    };
    response.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}
