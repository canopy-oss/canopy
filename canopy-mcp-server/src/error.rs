use canopy_protocol::rpc::{PluginStatus, RpcCode};
use canopy_services::{
    acp::AcpServiceError, bootstrap::BootstrapServiceError, rpc::PluginServiceError,
    user::UserServiceError,
};
use rmcp::{
    ErrorData as McpError,
    model::{CallToolResult, ContentBlock},
};
use serde::Serialize;

#[derive(Serialize)]
pub(crate) struct ToolErrorBody {
    code: RpcCode,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<serde_json::Value>,
}

/// MCP tool failure distinguishing model-visible tool errors from JSON-RPC protocol errors.
pub(crate) enum McpToolError {
    Tool(ToolErrorBody),
    Protocol(McpError),
}

impl McpToolError {
    fn tool(code: RpcCode, message: impl Into<String>) -> Self {
        Self::Tool(ToolErrorBody {
            code,
            message: message.into(),
            details: None,
        })
    }

    fn into_result(self) -> Result<CallToolResult, McpError> {
        match self {
            Self::Tool(body) => match serde_json::to_string(&body) {
                Ok(payload) => Ok(CallToolResult::error(vec![ContentBlock::text(payload)])),
                Err(error) => {
                    tracing::error!(%error, "failed to serialize MCP tool error");

                    Err(McpError::internal_error("error serialization failed", None))
                }
            },
            Self::Protocol(error) => Err(error),
        }
    }
}

/// Converts a service result into an MCP [`CallToolResult`] or protocol [`McpError`].
pub(crate) fn json_result<T, E>(result: Result<T, E>) -> Result<CallToolResult, McpError>
where
    T: Serialize,
    E: Into<McpToolError>,
{
    match result {
        Ok(value) => match serde_json::to_string(&value) {
            Ok(payload) => Ok(CallToolResult::success(vec![ContentBlock::text(payload)])),
            Err(error) => {
                tracing::error!(%error, "failed to serialize MCP tool response");

                Err(McpError::internal_error(
                    "response serialization failed",
                    None,
                ))
            }
        },
        Err(error) => error.into().into_result(),
    }
}

impl From<PluginStatus> for McpToolError {
    fn from(status: PluginStatus) -> Self {
        Self::Tool(ToolErrorBody {
            code: status.code,
            message: status.message,
            details: status.details,
        })
    }
}

impl From<BootstrapServiceError> for McpToolError {
    fn from(error: BootstrapServiceError) -> Self {
        match error {
            BootstrapServiceError::UserNotFound
            | BootstrapServiceError::TenantNotFound
            | BootstrapServiceError::TenantMissingSetup => {
                Self::Protocol(McpError::invalid_request(error.to_string(), None))
            }
            BootstrapServiceError::Internal(error) => {
                tracing::error!(%error, "MCP discover failed");

                Self::Protocol(McpError::internal_error("discovery is unavailable", None))
            }
        }
    }
}

impl From<PluginServiceError> for McpToolError {
    fn from(error: PluginServiceError) -> Self {
        match error {
            PluginServiceError::PluginInstanceNotFound => {
                Self::tool(RpcCode::NotFound, error.to_string())
            }
            PluginServiceError::InvalidRequest(message) => {
                Self::tool(RpcCode::InvalidArgument, message)
            }
            PluginServiceError::MissingServerModule => {
                Self::tool(RpcCode::Conflict, error.to_string())
            }
            PluginServiceError::Timeout => Self::tool(RpcCode::Internal, error.to_string()),
            PluginServiceError::PayloadTooLarge => {
                Self::Protocol(McpError::invalid_params(error.to_string(), None))
            }
            PluginServiceError::IdempotencyConflict => {
                Self::tool(RpcCode::Conflict, error.to_string())
            }
            PluginServiceError::IdempotencyKeyMismatch => {
                Self::tool(RpcCode::InvalidArgument, error.to_string())
            }
            PluginServiceError::PluginError(status) => Self::from(status),
            PluginServiceError::PluginFault(error) => {
                tracing::error!(%error, "MCP plugin fault");

                Self::tool(
                    RpcCode::Internal,
                    "plugin failed or returned an invalid response",
                )
            }
            PluginServiceError::InternalEngineError(error) => {
                tracing::error!(%error, "MCP plugin engine error");

                Self::Protocol(McpError::internal_error(
                    "plugin service is unavailable",
                    None,
                ))
            }
        }
    }
}

impl From<AcpServiceError> for McpToolError {
    fn from(error: AcpServiceError) -> Self {
        match error {
            AcpServiceError::NotFound => Self::tool(RpcCode::NotFound, error.to_string()),
            AcpServiceError::Forbidden | AcpServiceError::InsufficientScope(_) => {
                Self::tool(RpcCode::PermissionDenied, error.to_string())
            }
            AcpServiceError::InvalidAgentTransport(_) => {
                Self::tool(RpcCode::InvalidArgument, error.to_string())
            }
            AcpServiceError::Conflict => Self::tool(RpcCode::Conflict, error.to_string()),
            AcpServiceError::Transport(error) => {
                tracing::warn!(%error, "MCP ACP transport error");

                Self::Protocol(McpError::internal_error(
                    "agent transport is unavailable",
                    None,
                ))
            }
            AcpServiceError::Internal(error) => {
                tracing::error!(%error, "MCP ACP internal error");

                Self::Protocol(McpError::internal_error(
                    "agent service is unavailable",
                    None,
                ))
            }
        }
    }
}

impl From<UserServiceError> for McpToolError {
    fn from(error: UserServiceError) -> Self {
        match error {
            UserServiceError::NotFound | UserServiceError::TokenNotFound => {
                Self::tool(RpcCode::NotFound, error.to_string())
            }
            UserServiceError::InactiveUser
            | UserServiceError::SessionRequired
            | UserServiceError::ForbiddenScope => {
                Self::tool(RpcCode::PermissionDenied, error.to_string())
            }
            UserServiceError::EmptyScopes
            | UserServiceError::InvalidExpiration
            | UserServiceError::BatchTooLarge
            | UserServiceError::InvalidImageMediaType => {
                Self::tool(RpcCode::InvalidArgument, error.to_string())
            }
            UserServiceError::Internal(error) => {
                tracing::error!(%error, "MCP user service error");

                Self::Protocol(McpError::internal_error(
                    "user service is unavailable",
                    None,
                ))
            }
        }
    }
}
