/// HTTP header carrying the numeric gRPC-style RPC status code (`0..=16`).
pub const RPC_STATUS_HEADER: &str = "x-rpc-status";

/// HTTP header carrying the human-readable RPC status message on plugin errors.
pub const RPC_MESSAGE_HEADER: &str = "x-rpc-message";

#[cfg(feature = "server")]
use std::sync::Arc;

#[cfg(feature = "server")]
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderName, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
#[cfg(feature = "server")]
use canopy_protocol::{PluginInstanceId, rpc::RpcRequest};
#[cfg(feature = "server")]
use canopy_services::rpc::{DescribedPluginInstance, PluginService, PluginServiceError};
#[cfg(feature = "server")]
use serde::Serialize;
#[cfg(feature = "server")]
use serde_json::Value;
#[cfg(feature = "server")]
use tower_http::set_header::SetResponseHeaderLayer;

#[cfg(feature = "server")]
use super::extractors::session::AuthenticatedSession;

/// Successful RPC HTTP response wrapping a JSON payload with `x-rpc-status: 0`.
#[cfg(feature = "server")]
pub struct RpcResponseBody<T>(pub T);

#[cfg(feature = "server")]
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
#[cfg(feature = "server")]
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

#[cfg(feature = "server")]
async fn handle_describe(
    session: AuthenticatedSession,
    State(service): State<Arc<PluginService>>,
    Path(instance_id): Path<PluginInstanceId>,
) -> Result<Json<DescribedPluginInstance>, RpcHttpError> {
    let described = service
        .describe_instance(session.tenant_id(), session.user_id(), instance_id)
        .await?;

    Ok(Json(described))
}

#[cfg(feature = "server")]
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

#[cfg(feature = "server")]
struct RpcHttpError(PluginServiceError);

#[cfg(feature = "server")]
impl From<PluginServiceError> for RpcHttpError {
    fn from(value: PluginServiceError) -> Self {
        Self(value)
    }
}

#[cfg(feature = "server")]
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

#[cfg(all(test, feature = "server"))]
pub(in crate::routes) mod tests;
