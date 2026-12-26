use std::sync::Arc;

use axum::{
    Json, Router,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::Response,
    routing::get,
};
use axum_extra::extract::WithRejection;
use canopy_protocol::{
    JsonObject, PluginFilePath, PluginName, UserId,
    chrono::{DateTime, Utc},
};
use canopy_server_repositories::plugin::{InstalledPlugin, PluginDescription};
use canopy_services::plugins::{PluginDataService, PluginDataServiceError};
use futures_util::TryStreamExt;
use serde::{Deserialize, Serialize};
use tokio_util::io::{ReaderStream, StreamReader};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use super::{
    ApiError, ErrorResponse,
    extractors::session::{ApiAdminWrite, ApiPrincipal, ApiRead},
};

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ScopedPluginPath {
    pub scope: String,
    pub name: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct UnscopedPluginPath {
    pub name: String,
    pub path: String,
}

#[derive(Clone)]
struct PluginAssetRouteState {
    service: Arc<PluginDataService>,
    disable_cache: bool,
}

#[allow(dead_code)]
#[derive(utoipa::ToSchema)]
#[schema(value_type = String, format = Binary)]
struct PluginArchiveBody(Vec<u8>);

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub(super) struct InstalledPluginResponse {
    pub name: String,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, value_type = Option<Object>)]
    pub config_schema: Option<serde_json::Value>,
    pub digest: String,
    #[schema(value_type = String, format = DateTime)]
    pub installed_at: DateTime<Utc>,
    #[schema(value_type = Uuid)]
    pub installed_by: UserId,
}

impl From<InstalledPlugin> for InstalledPluginResponse {
    fn from(value: InstalledPlugin) -> Self {
        Self {
            name: value.name.to_string(),
            version: value.version.to_string(),
            display_name: value.display_name,
            description: value.description,
            config_schema: value.config_schema,
            digest: value.digest.to_string(),
            installed_at: value.installed_at,
            installed_by: value.installed_by,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub(super) struct InstalledPluginListResponse {
    pub plugins: Vec<InstalledPluginResponse>,
}

impl From<Vec<InstalledPlugin>> for InstalledPluginListResponse {
    fn from(value: Vec<InstalledPlugin>) -> Self {
        Self {
            plugins: value.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct RemovePluginQuery {
    name: String,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct EnableDefaultPluginRequest {
    name: String,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct SetRootPluginRequest {
    name: String,
    #[serde(default)]
    #[schema(nullable = false, value_type = Option<Object>)]
    config: Option<JsonObject>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub(super) struct RootPluginResponse {
    pub instance_id: Uuid,
    pub name: String,
    pub version: String,
}

impl From<PluginDescription> for RootPluginResponse {
    fn from(value: PluginDescription) -> Self {
        Self {
            instance_id: value.instance_id.into(),
            name: value.name.to_string(),
            version: value.version.to_string(),
        }
    }
}

impl From<PluginDataServiceError> for ApiError {
    fn from(error: PluginDataServiceError) -> Self {
        match error {
            PluginDataServiceError::Forbidden => {
                Self::new(StatusCode::FORBIDDEN, "Tenant management role required")
            }
            PluginDataServiceError::InsufficientScope(_) => {
                Self::new(StatusCode::FORBIDDEN, "Insufficient scope")
            }
            PluginDataServiceError::NotFound => {
                Self::new(StatusCode::NOT_FOUND, "Installed plugin not found")
            }
            PluginDataServiceError::InUse => Self::new(
                StatusCode::CONFLICT,
                "Plugin is still referenced by active instances",
            ),
            PluginDataServiceError::TooLarge { .. } => {
                Self::new(StatusCode::PAYLOAD_TOO_LARGE, "Plugin archive too large")
            }
            PluginDataServiceError::InvalidPackage(reason) => Self::new(
                StatusCode::BAD_REQUEST,
                format!("Invalid plugin package: {reason}"),
            ),
            PluginDataServiceError::Internal(error) => {
                tracing::error!(%error, "plugin data request failed");

                Self::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
            }
        }
    }
}

pub fn api_router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Arc<PluginDataService>: axum::extract::FromRef<S>,
{
    super::no_store(
        OpenApiRouter::default()
            .routes(routes!(
                list_installed_plugins,
                install_plugin,
                remove_installed_plugin
            ))
            .routes(routes!(enable_default_plugin))
            .routes(routes!(set_root_plugin)),
    )
}

/// Lists plugin packages installed for the authenticated tenant.
#[utoipa::path(
    get,
    path = "/api/plugins",
    tag = "plugins",
    operation_id = "list_installed_plugins",
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Installed plugins", body = InstalledPluginListResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Access denied", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn list_installed_plugins(
    principal: ApiPrincipal<ApiRead>,
    State(plugins): State<Arc<PluginDataService>>,
) -> Result<Json<InstalledPluginListResponse>, ApiError> {
    let installed = plugins.list(&principal).await?;

    Ok(Json(installed.into()))
}

/// Installs or updates a plugin package from an `npm pack` `.tgz` archive.
#[utoipa::path(
    post,
    path = "/api/plugins",
    tag = "plugins",
    operation_id = "install_plugin",
    request_body(content = PluginArchiveBody, content_type = "application/octet-stream"),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 201, description = "Plugin installed", body = InstalledPluginResponse),
        (status = 400, description = "Invalid plugin archive", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Access denied", body = ErrorResponse),
        (status = 413, description = "Plugin archive too large", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn install_plugin(
    principal: ApiPrincipal<ApiAdminWrite>,
    State(plugins): State<Arc<PluginDataService>>,
    body: Body,
) -> Result<(StatusCode, Json<InstalledPluginResponse>), ApiError> {
    let stream = body
        .into_data_stream()
        .map_err(|error| std::io::Error::other(error.to_string()));

    let installed = plugins
        .install(&principal, StreamReader::new(stream))
        .await?;

    Ok((StatusCode::CREATED, Json(installed.into())))
}

/// Removes an installed plugin package from the authenticated tenant.
#[utoipa::path(
    delete,
    path = "/api/plugins",
    tag = "plugins",
    operation_id = "remove_installed_plugin",
    params(RemovePluginQuery),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Plugin removed", body = InstalledPluginResponse),
        (status = 400, description = "Invalid plugin name", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Access denied", body = ErrorResponse),
        (status = 404, description = "Installed plugin not found", body = ErrorResponse),
        (status = 409, description = "Plugin is in use", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn remove_installed_plugin(
    principal: ApiPrincipal<ApiAdminWrite>,
    State(plugins): State<Arc<PluginDataService>>,
    WithRejection(Query(query), _): WithRejection<Query<RemovePluginQuery>, ApiError>,
) -> Result<Json<InstalledPluginResponse>, ApiError> {
    let name = parse_name(&query.name)?;
    let removed = plugins.remove(&principal, name).await?;

    Ok(Json(removed.into()))
}

/// Re-enables a server default plugin for the authenticated tenant, removing any tenant override.
#[utoipa::path(
    post,
    path = "/api/plugins/enable",
    tag = "plugins",
    operation_id = "enable_default_plugin",
    request_body = EnableDefaultPluginRequest,
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Default plugin enabled", body = InstalledPluginResponse),
        (status = 400, description = "Invalid plugin name", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Access denied", body = ErrorResponse),
        (status = 404, description = "Default plugin not found", body = ErrorResponse),
        (status = 415, description = "Expected JSON", body = ErrorResponse),
        (status = 422, description = "Invalid request fields", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn enable_default_plugin(
    principal: ApiPrincipal<ApiAdminWrite>,
    State(plugins): State<Arc<PluginDataService>>,
    WithRejection(Json(body), _): WithRejection<Json<EnableDefaultPluginRequest>, ApiError>,
) -> Result<Json<InstalledPluginResponse>, ApiError> {
    let name = parse_name(&body.name)?;
    let enabled = plugins.enable_default(&principal, name).await?;

    Ok(Json(enabled.into()))
}

/// Creates a new root plugin instance from an installed plugin and sets it for the tenant.
#[utoipa::path(
    put,
    path = "/api/tenant/root-plugin",
    tag = "plugins",
    operation_id = "set_root_plugin",
    request_body = SetRootPluginRequest,
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Root plugin updated", body = RootPluginResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Access denied", body = ErrorResponse),
        (status = 404, description = "Installed plugin not found", body = ErrorResponse),
        (status = 415, description = "Expected JSON", body = ErrorResponse),
        (status = 422, description = "Invalid request fields", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn set_root_plugin(
    principal: ApiPrincipal<ApiAdminWrite>,
    State(plugins): State<Arc<PluginDataService>>,
    WithRejection(Json(body), _): WithRejection<Json<SetRootPluginRequest>, ApiError>,
) -> Result<Json<RootPluginResponse>, ApiError> {
    let name = parse_name(&body.name)?;

    let root = plugins
        .set_root_plugin(&principal, name, body.config.unwrap_or_default())
        .await?;

    Ok(Json(root.into()))
}

fn parse_name(name: &str) -> Result<PluginName, ApiError> {
    PluginName::new(name).map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "Invalid plugin name"))
}

pub fn router(service: Arc<PluginDataService>, disable_cache: bool) -> Router {
    let state = PluginAssetRouteState {
        service,
        disable_cache,
    };

    Router::new()
        .route("/plugins/{name}/files/{*path}", get(unscoped_file))
        .route("/plugins/{scope}/{name}/files/{*path}", get(scoped_file))
        .with_state(state)
}

async fn unscoped_file(
    principal: ApiPrincipal<ApiRead>,
    headers: HeaderMap,
    State(state): State<PluginAssetRouteState>,
    Path(path): Path<UnscopedPluginPath>,
) -> Result<Response, StatusCode> {
    serve_asset(&principal, &headers, &state, &path.name, &path.path).await
}

async fn scoped_file(
    principal: ApiPrincipal<ApiRead>,
    headers: HeaderMap,
    State(state): State<PluginAssetRouteState>,
    Path(path): Path<ScopedPluginPath>,
) -> Result<Response, StatusCode> {
    if !path.scope.starts_with('@') {
        return Err(StatusCode::NOT_FOUND);
    }

    let full_name = format!("{}/{}", path.scope, path.name);

    serve_asset(&principal, &headers, &state, &full_name, &path.path).await
}

async fn serve_asset(
    principal: &ApiPrincipal<ApiRead>,
    headers: &HeaderMap,
    state: &PluginAssetRouteState,
    name: &str,
    path: &str,
) -> Result<Response, StatusCode> {
    let name = PluginName::new(name).map_err(|_| StatusCode::NOT_FOUND)?;
    let path = PluginFilePath::new(path).map_err(|_| StatusCode::NOT_FOUND)?;

    let asset = state
        .service
        .file(&principal, &name, &path)
        .await
        .map_err(map_asset_error)?;

    let cache_control = if state.disable_cache {
        "no-store"
    } else {
        asset.cache_control
    };

    if !state.disable_cache
        && headers
            .get(header::IF_NONE_MATCH)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|tag| tag.trim() == asset.etag)
    {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, asset.etag)
            .header(header::CACHE_CONTROL, cache_control)
            .body(Body::empty())
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR);
    }

    Response::builder()
        .header(header::ETAG, asset.etag)
        .header(header::CACHE_CONTROL, cache_control)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(
            header::CONTENT_SECURITY_POLICY,
            asset.content_security_policy,
        )
        .header(header::CONTENT_TYPE, asset.content_type)
        .body(Body::from_stream(ReaderStream::new(asset.body)))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

fn map_asset_error(error: PluginDataServiceError) -> StatusCode {
    match error {
        PluginDataServiceError::Forbidden | PluginDataServiceError::InsufficientScope(_) => {
            StatusCode::FORBIDDEN
        }
        PluginDataServiceError::NotFound => StatusCode::NOT_FOUND,
        other => {
            tracing::error!(error = %other, "failed to load plugin asset");

            StatusCode::INTERNAL_SERVER_ERROR
        }
    }
}

#[cfg(test)]
mod tests;
