use canopy_rpc::{RpcRequest, RpcResponse};
use dioxus::prelude::*;

#[cfg(feature = "server")]
use {
    axum::Extension,
    canopy_services::rpc::{RpcService, RpcServiceError},
    std::sync::Arc,
};

/// Invoke a named function on the configured root plugin's server component.
#[post("/api/rpc", service: Extension<Arc<RpcService>>)]
pub async fn request(data: RpcRequest) -> Result<RpcResponse> {
    let request_id = data.request_id;
    let (code, data) = match service.invoke(&data.function, data.data).await {
        Ok(value) => (200, value),
        Err(error) => {
            let code = match &error {
                RpcServiceError::InvalidFunction(_) => 404,
                RpcServiceError::InvalidArguments(_) => 400,
                RpcServiceError::PayloadTooLarge => 413,
                RpcServiceError::Busy => 503,
                RpcServiceError::Timeout => 504,
                RpcServiceError::Execution(_) => 500,
            };
            let message = if matches!(error, RpcServiceError::Execution(_)) {
                tracing::error!(%error, "server plugin RPC failed");
                "plugin execution failed".to_owned()
            } else {
                error.to_string()
            };

            (code, serde_json::json!({ "error": message }))
        }
    };

    Ok(RpcResponse {
        request_id,
        code: Some(code),
        data,
    })
}

#[cfg(all(test, feature = "server"))]
mod tests;
