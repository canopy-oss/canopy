use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderName, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use canopy_protocol::{
    PluginApiManifest, PluginInstanceId,
    rpc::{RPC_MESSAGE_HEADER, RPC_STATUS_HEADER, RpcRequest},
};
use canopy_services::rpc::{PluginService, PluginServiceError};
use serde::Serialize;
use serde_json::Value;
use tower_http::set_header::SetResponseHeaderLayer;

use super::extractors::session::AuthenticatedSession;

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub(super) struct PluginInstance {
    instance_id: uuid::Uuid,
    name: String,
    version: String,
}

impl From<canopy_services::rpc::PluginDescription> for PluginInstance {
    fn from(value: canopy_services::rpc::PluginDescription) -> Self {
        Self {
            instance_id: value.instance_id.into(),
            name: value.name.to_string(),
            version: value.version.to_string(),
        }
    }
}

#[derive(Serialize)]
struct DescribedPluginInstance {
    plugin: PluginInstance,
    #[serde(flatten)]
    manifest: Arc<PluginApiManifest>,
}

impl From<canopy_services::rpc::DescribedPluginInstance> for DescribedPluginInstance {
    fn from(value: canopy_services::rpc::DescribedPluginInstance) -> Self {
        Self {
            plugin: value.plugin.into(),
            manifest: value.manifest,
        }
    }
}

/// Successful RPC HTTP response wrapping a JSON payload with `x-rpc-status: 0`.
pub struct RpcResponseBody<T>(pub T);

impl<T: Serialize> IntoResponse for RpcResponseBody<T> {
    fn into_response(self) -> Response {
        (
            [(
                HeaderName::from_static(RPC_STATUS_HEADER),
                HeaderValue::from_static("0"),
            )],
            Json(self.0),
        )
            .into_response()
    }
}

/// Registers the authenticated plugin RPC endpoints.
pub fn router(service: Arc<PluginService>) -> Router {
    Router::new()
        .route(
            "/api/rpc/{instance_id}",
            get(handle_describe).post(handle_rpc),
        )
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        ))
        .with_state(service)
}

async fn handle_describe(
    session: AuthenticatedSession,
    State(service): State<Arc<PluginService>>,
    Path(instance_id): Path<PluginInstanceId>,
) -> Result<Json<DescribedPluginInstance>, RpcHttpError> {
    let described = service
        .describe_instance(session.tenant_id(), session.user_id(), instance_id)
        .await?;

    Ok(Json(described.into()))
}

async fn handle_rpc(
    session: AuthenticatedSession,
    State(service): State<Arc<PluginService>>,
    Path(instance_id): Path<PluginInstanceId>,
    Json(data): Json<RpcRequest>,
) -> Result<RpcResponseBody<Value>, RpcHttpError> {
    let data = service
        .execute_rpc(session.tenant_id(), session.user_id(), instance_id, data)
        .await?;

    Ok(RpcResponseBody(data))
}

struct RpcHttpError(PluginServiceError);

impl From<PluginServiceError> for RpcHttpError {
    fn from(value: PluginServiceError) -> Self {
        Self(value)
    }
}

impl IntoResponse for RpcHttpError {
    fn into_response(self) -> Response {
        match self.0 {
            PluginServiceError::PluginError(status) => {
                let mut response = match status.details {
                    Some(details) => (StatusCode::OK, Json(details)).into_response(),
                    None => StatusCode::OK.into_response(),
                };

                response.headers_mut().insert(
                    HeaderName::from_static(RPC_STATUS_HEADER),
                    HeaderValue::from(u16::from(status.code as u8)),
                );

                if let Ok(message) = HeaderValue::from_str(&status.message) {
                    response
                        .headers_mut()
                        .insert(HeaderName::from_static(RPC_MESSAGE_HEADER), message);
                }

                response
            }
            PluginServiceError::PluginInstanceNotFound => {
                (StatusCode::BAD_REQUEST, "Plugin instance not found").into_response()
            }
            PluginServiceError::MissingServerModule => {
                (StatusCode::BAD_REQUEST, "Plugin has no server module").into_response()
            }
            PluginServiceError::PayloadTooLarge => {
                (StatusCode::PAYLOAD_TOO_LARGE, "RPC payload is too large").into_response()
            }
            PluginServiceError::Timeout => {
                (StatusCode::GATEWAY_TIMEOUT, "Plugin execution timed out").into_response()
            }
            PluginServiceError::InternalEngineError(error) => {
                tracing::error!(%error, "failed to load plugin RPC");

                (StatusCode::INTERNAL_SERVER_ERROR, "Plugin execution failed").into_response()
            }
            PluginServiceError::PluginFault(error) => {
                tracing::error!(%error, "plugin RPC execution failed");

                (StatusCode::BAD_GATEWAY, "Plugin execution failed").into_response()
            }
        }
    }
}

#[cfg(test)]
pub(in crate::routes) mod tests;
