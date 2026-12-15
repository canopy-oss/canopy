use canopy_services::{bootstrap::BootstrapServiceError, rpc::PluginServiceError};
use rmcp::{
    ErrorData as McpError,
    model::{CallToolResult, ContentBlock},
};
use serde::Serialize;

fn tool_error_json(payload: serde_json::Value) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(payload.to_string())])
}

pub(crate) struct McpToolResult(Result<CallToolResult, McpError>);

impl McpToolResult {
    pub(crate) fn into_result(self) -> Result<CallToolResult, McpError> {
        self.0
    }
}

impl<T: Serialize, E: Into<Self>> From<Result<T, E>> for McpToolResult {
    fn from(result: Result<T, E>) -> Self {
        match result {
            Ok(value) => match serde_json::to_string(&value) {
                Ok(payload) => Self(Ok(CallToolResult::success(vec![ContentBlock::text(
                    payload,
                )]))),
                Err(error) => {
                    tracing::error!(%error, "failed to serialize MCP tool response");

                    Self(Err(McpError::internal_error(
                        "response serialization failed",
                        None,
                    )))
                }
            },
            Err(error) => error.into(),
        }
    }
}

impl From<BootstrapServiceError> for McpToolResult {
    fn from(error: BootstrapServiceError) -> Self {
        let error = match error {
            BootstrapServiceError::UserNotFound | BootstrapServiceError::TenantNotFound => {
                McpError::invalid_request("authenticated principal was not found", None)
            }
            BootstrapServiceError::Internal(error) => {
                tracing::error!(%error, "MCP discover failed");

                McpError::internal_error("discovery is unavailable", None)
            }
            BootstrapServiceError::TenantMissingSetup => {
                McpError::invalid_request("tenant has not been configured", None)
            }
        };

        Self(Err(error))
    }
}

impl From<PluginServiceError> for McpToolResult {
    fn from(error: PluginServiceError) -> Self {
        let result = match error {
            PluginServiceError::PluginInstanceNotFound => Ok(tool_error_json(serde_json::json!({
                "code": "not_found",
                "message": "plugin instance not found",
            }))),
            PluginServiceError::MissingServerModule => Ok(tool_error_json(serde_json::json!({
                "code": "failed_precondition",
                "message": "plugin does not contain a server module",
            }))),
            PluginServiceError::PayloadTooLarge => Err(McpError::invalid_params(
                "RPC payload exceeds maximum allowed size",
                None,
            )),
            PluginServiceError::PluginError(status) => Ok(tool_error_json(serde_json::json!({
                "code": status.code,
                "message": status.message,
                "details": status.details,
            }))),
            PluginServiceError::Timeout => Ok(tool_error_json(serde_json::json!({
                "code": "deadline_exceeded",
                "message": "plugin execution timed out",
            }))),
            PluginServiceError::PluginFault(error) => {
                tracing::error!(%error, "MCP plugin fault");

                Ok(tool_error_json(serde_json::json!({
                    "code": "internal",
                    "message": "plugin failed or returned an invalid response",
                })))
            }
            PluginServiceError::InternalEngineError(error) => {
                tracing::error!(%error, "MCP plugin engine error");

                Err(McpError::internal_error(
                    "plugin service is unavailable",
                    None,
                ))
            }
        };

        Self(result)
    }
}
