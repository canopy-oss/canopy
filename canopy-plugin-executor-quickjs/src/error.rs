use canopy_protocol::rpc::PluginStatus;
use canopy_services::{
    plugins::PluginDataCacheError,
    rpc::{PluginData, PluginExecutorError},
};

/// Errors produced by [`crate::QuickJsPluginExecutor`].
#[derive(Debug, thiserror::Error)]
pub enum QuickJsExecutorError {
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

impl QuickJsExecutorError {
    pub(crate) fn plugin(error: impl Into<anyhow::Error>) -> Self {
        Self::PluginFault(error.into())
    }

    pub(crate) fn clone_shared(shared: &std::sync::Arc<Self>) -> Self {
        match shared.as_ref() {
            Self::MissingServerModule => Self::MissingServerModule,
            Self::PluginError(status) => Self::PluginError(status.clone()),
            Self::Timeout => Self::Timeout,
            Self::PluginFault(error) => Self::PluginFault(anyhow::anyhow!("{error}")),
            Self::Internal(error) => Self::Internal(anyhow::anyhow!("{error}")),
        }
    }
}

impl From<tokio::time::error::Elapsed> for QuickJsExecutorError {
    fn from(_: tokio::time::error::Elapsed) -> Self {
        Self::Timeout
    }
}

impl From<PluginDataCacheError> for QuickJsExecutorError {
    fn from(error: PluginDataCacheError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<std::io::Error> for QuickJsExecutorError {
    fn from(error: std::io::Error) -> Self {
        Self::Internal(error.into())
    }
}

impl From<serde_json::Error> for QuickJsExecutorError {
    fn from(error: serde_json::Error) -> Self {
        Self::PluginFault(error.into())
    }
}

impl From<QuickJsExecutorError> for PluginExecutorError {
    fn from(error: QuickJsExecutorError) -> Self {
        match error {
            QuickJsExecutorError::MissingServerModule => Self::MissingServerModule,
            QuickJsExecutorError::PluginError(status) => Self::PluginError(status),
            QuickJsExecutorError::Timeout => Self::Timeout,
            QuickJsExecutorError::PluginFault(error) => Self::PluginFault(error),
            QuickJsExecutorError::Internal(error) => Self::Internal(error),
        }
    }
}
