use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    extract::{Path, State},
    http::{StatusCode, header},
    response::Response,
    routing::get,
};
use canopy_services::plugin_assets::{AssetRequest, PluginAssetService, PluginAssetsServiceError};
use tokio_util::io::ReaderStream;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PluginPath {
    pub namespace: String,
    pub name: String,
    pub version: String,
    pub path: String,
}

#[derive(Clone)]
struct PluginAssetRouteState {
    service: Arc<PluginAssetService>,
    disable_cache: bool,
}

pub fn router(service: Arc<PluginAssetService>, disable_cache: bool) -> Router {
    let state = PluginAssetRouteState {
        service,
        disable_cache,
    };

    Router::new()
        .route(
            "/plugins/{namespace}/{name}/{version}/files/{*path}",
            get(file),
        )
        .with_state(state)
}

async fn file(
    State(state): State<PluginAssetRouteState>,
    Path(path): Path<PluginPath>,
) -> Result<Response, StatusCode> {
    let asset = state
        .service
        .file(AssetRequest {
            name: &format!("{}/{}", path.namespace, path.name),
            version: &path.version,
            path: &path.path,
        })
        .await
        .map_err(map_asset_error)?;

    let cache_control = if state.disable_cache {
        "no-store"
    } else {
        asset.cache_control
    };

    let response = Response::builder()
        .header(header::CACHE_CONTROL, cache_control)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(
            header::CONTENT_SECURITY_POLICY,
            asset.content_security_policy,
        )
        .header(header::CONTENT_TYPE, asset.content_type)
        .body(Body::from_stream(ReaderStream::new(asset.body)));

    response.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

fn map_asset_error(error: PluginAssetsServiceError) -> StatusCode {
    match error {
        PluginAssetsServiceError::NotFound => StatusCode::NOT_FOUND,
        PluginAssetsServiceError::Repository(error) => {
            tracing::error!(%error, "failed to read plugin asset");
            StatusCode::INTERNAL_SERVER_ERROR
        }
    }
}

#[cfg(test)]
mod tests;
