use canopy_plugin_cache::PluginCacheError;
use canopy_protocol::rpc::PluginStatus;
use canopy_services::rpc::{PluginData, PluginExecutorError};

use crate::canopy::server_plugin::plugin_runtime_service::RuntimeError;

/// Errors produced by [`crate::WasmtimePluginExecutor`].
#[derive(Debug, thiserror::Error)]
pub enum WasmtimeExecutorError {
    #[error("plugin does not contain server module")]
    MissingServerModule,
    #[error("{}", .0.value)]
    PluginError(PluginData<PluginStatus>),
    #[error("plugin execution timed out")]
    Timeout,
    #[error("plugin fault: {0}")]
    PluginFault(#[source] anyhow::Error),
    #[error("internal executor error: {0}")]
    Internal(#[source] anyhow::Error),
}

impl WasmtimeExecutorError {
    pub(crate) fn plugin(error: wasmtime::Error) -> Self {
        Self::PluginFault(error.into())
    }
}

impl From<wasmtime::Error> for WasmtimeExecutorError {
    fn from(error: wasmtime::Error) -> Self {
        Self::Internal(error.into())
    }
}

impl From<tokio::time::error::Elapsed> for WasmtimeExecutorError {
    fn from(_: tokio::time::error::Elapsed) -> Self {
        Self::Timeout
    }
}

impl From<PluginCacheError> for WasmtimeExecutorError {
    fn from(error: PluginCacheError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<std::io::Error> for WasmtimeExecutorError {
    fn from(error: std::io::Error) -> Self {
        Self::Internal(error.into())
    }
}

impl From<tokio::task::JoinError> for WasmtimeExecutorError {
    fn from(error: tokio::task::JoinError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<serde_json::Error> for WasmtimeExecutorError {
    fn from(error: serde_json::Error) -> Self {
        Self::PluginFault(error.into())
    }
}

impl From<RuntimeError> for WasmtimeExecutorError {
    fn from(error: RuntimeError) -> Self {
        match error {
            RuntimeError::InvalidArgument(message) => Self::PluginFault(anyhow::anyhow!(message)),
            RuntimeError::Engine(message) => Self::Internal(anyhow::anyhow!(message)),
        }
    }
}

impl From<WasmtimeExecutorError> for PluginExecutorError {
    fn from(error: WasmtimeExecutorError) -> Self {
        match error {
            WasmtimeExecutorError::MissingServerModule => Self::MissingServerModule,
            WasmtimeExecutorError::PluginError(status) => Self::PluginError(status),
            WasmtimeExecutorError::Timeout => Self::Timeout,
            WasmtimeExecutorError::PluginFault(error) => Self::PluginFault(error),
            WasmtimeExecutorError::Internal(error) => Self::Internal(error),
        }
    }
}
