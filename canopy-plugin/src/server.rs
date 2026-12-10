use serde::{Serialize, de::DeserializeOwned};

use crate::{
    IntoPluginError, IntoPluginStatus, InvokeResponse, PluginError, PluginEvent, PluginStatus,
    RequestContext, RpcCode, RpcError, canopy::server_plugin::storage::ObjectRepositoryError,
};

/// Context passed to server RPC handlers for reading caller metadata and emitting events.
pub struct RpcContext {
    request: RequestContext,
    events: Vec<PluginEvent>,
}

impl RpcContext {
    pub fn new(request: RequestContext) -> Self {
        Self {
            request,
            events: Vec::new(),
        }
    }

    pub fn request(&self) -> &RequestContext {
        &self.request
    }

    /// Buffer a JSON event to be published if the handler returns `Ok`.
    pub fn emit<T: Serialize>(
        &mut self,
        name: impl Into<String>,
        payload: &T,
    ) -> Result<(), serde_json::Error> {
        let payload = serde_json::to_string(payload)?;

        self.events.push(PluginEvent {
            name: name.into(),
            payload,
        });

        Ok(())
    }

    pub fn into_events(self) -> Vec<PluginEvent> {
        self.events
    }
}

impl<E> From<ObjectRepositoryError> for RpcError<E> {
    fn from(error: ObjectRepositoryError) -> Self {
        Self::Other(anyhow::anyhow!("Storage operation failed: {error:?}"))
    }
}

impl IntoPluginError for anyhow::Error {
    fn into_plugin_error(self) -> PluginError {
        PluginError::RuntimeError(self.to_string())
    }
}

impl IntoPluginError for PluginError {
    fn into_plugin_error(self) -> PluginError {
        self
    }
}

impl<E: IntoPluginStatus> IntoPluginError for RpcError<E> {
    fn into_plugin_error(self) -> PluginError {
        match self {
            Self::Plugin(error) => error.into_plugin_error(),
            Self::Other(error) => PluginError::RuntimeError(error.to_string()),
        }
    }
}

/// Deserialize JSON RPC arguments, returning an `InvalidArgument` plugin status on failure.
pub fn decode_args<T: DeserializeOwned>(args: &str) -> Result<T, PluginError> {
    serde_json::from_str(args).map_err(|error| {
        PluginError::Status(PluginStatus {
            code: RpcCode::InvalidArgument as u8,
            message: error.to_string(),
            details: None,
        })
    })
}

/// Serialize a handler return value and buffered events into a WIT [`InvokeResponse`].
pub fn encode_response<T: Serialize>(
    value: T,
    events: Vec<PluginEvent>,
) -> Result<InvokeResponse, PluginError> {
    let data = serde_json::to_string(&value)
        .map_err(|error| PluginError::RuntimeError(error.to_string()))?;

    Ok(InvokeResponse { data, events })
}

/// Build an `Unimplemented` plugin status for an unknown RPC function name.
pub fn unknown_function_error(name: String) -> PluginError {
    PluginError::Status(PluginStatus {
        code: RpcCode::Unimplemented as u8,
        message: format!("Unknown function: {name}"),
        details: None,
    })
}
