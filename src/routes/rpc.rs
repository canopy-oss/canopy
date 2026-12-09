use canopy_protocol::rpc::{RpcRequest, RpcResponse};
use dioxus::prelude::*;

#[cfg(feature = "server")]
use {
    super::extractors::session::AuthenticatedSession,
    axum::Extension,
    canopy_services::rpc::{PluginService, PluginServiceError},
    std::sync::Arc,
};

/// Invoke a named function on a plugin instance within the authenticated tenant.
#[post("/api/rpc", session: AuthenticatedSession, service: Extension<Arc<PluginService>>)]
pub async fn request(instance_id: String, data: RpcRequest) -> Result<RpcResponse, HttpError> {
    if let Some(context) = FullstackContext::current() {
        context.add_response_header(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
    }

    let instance_id = instance_id.parse().map_err(|_| {
        HttpError::new(
            axum::http::StatusCode::BAD_REQUEST,
            "Invalid plugin instance ID",
        )
    })?;

    let request_id = data.request_id;

    match service
        .execute_rpc(session.tenant_id(), session.user_id(), instance_id, data)
        .await
    {
        Ok(response) => Ok(response),
        Err(error) => {
            let (code, message) = rpc_error(error);

            Ok(RpcResponse {
                request_id,
                code: Some(code),
                data: serde_json::json!({ "error": message }),
            })
        }
    }
}

#[cfg(feature = "server")]
fn rpc_error(error: PluginServiceError) -> (u16, &'static str) {
    match error {
        PluginServiceError::PluginInstanceNotFound => (404, "Plugin instance not found"),
        PluginServiceError::MissingServerModule => (404, "Plugin has no server module"),
        PluginServiceError::Busy => (503, "Plugin execution capacity is exhausted"),
        PluginServiceError::Timeout => (504, "Plugin execution timed out"),
        PluginServiceError::InternalEngineError(error) => {
            tracing::error!(%error, "failed to load plugin RPC");

            (500, "Plugin execution failed")
        }
        PluginServiceError::PluginRuntimeError(error) => {
            tracing::error!(%error, "plugin RPC execution failed");

            (500, "Plugin execution failed")
        }
    }
}

#[cfg(all(test, feature = "server"))]
mod tests;
