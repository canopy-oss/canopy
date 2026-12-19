use serde::{Serialize, de::DeserializeOwned};

use crate::{
    IntoPluginError, IntoPluginStatus, InvokeResponse, PluginError, PluginEvent, PluginPolicy,
    PluginStatus, RequestContext, RpcCode, RpcError, runtime::PluginRuntimeService,
};

/// Delivery options for an emitted plugin event.
#[derive(Debug, Clone, Default)]
pub struct EmitOptions {
    pub access: PluginPolicy,
}

impl EmitOptions {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_access(mut self, access: PluginPolicy) -> Self {
        self.access = access;

        self
    }
}

/// Context passed to server RPC handlers for reading caller metadata, configuration, accessing runtime services, and emitting events.
pub struct RpcContext<C = serde_json::Value> {
    request: RequestContext,
    config: C,
    events: Vec<PluginEvent>,
    runtime: PluginRuntimeService,
}

impl<C: DeserializeOwned> TryFrom<RequestContext> for RpcContext<C> {
    type Error = PluginError;

    fn try_from(request: RequestContext) -> Result<Self, Self::Error> {
        let config = serde_json::from_str(&request.config).map_err(|error| {
            PluginError::RuntimeError(format!("invalid plugin configuration: {error}"))
        })?;

        Ok(Self {
            request,
            config,
            events: Vec::new(),
            runtime: PluginRuntimeService::new(),
        })
    }
}

impl<C> RpcContext<C> {
    pub fn request(&self) -> &RequestContext {
        &self.request
    }

    /// Return the host runtime service for storage and child plugin instance operations.
    pub fn runtime(&self) -> &PluginRuntimeService {
        &self.runtime
    }

    /// Return the deserialized plugin instance configuration.
    pub fn config(&self) -> &C {
        &self.config
    }

    /// Buffer a tagged JSON event (`{ "name": ..., "payload": ... }`) with [`EmitOptions`] to be published if the handler returns `Ok`.
    pub fn emit_event<T: Serialize>(
        &mut self,
        event: &T,
        options: EmitOptions,
    ) -> Result<(), serde_json::Error> {
        let (name, payload) = decode_tagged_event(event)?;
        let payload = serde_json::to_string(&payload)?;

        self.events.push(PluginEvent {
            name,
            payload,
            access: options.access.into(),
        });

        Ok(())
    }

    pub fn into_events(self) -> Vec<PluginEvent> {
        self.events
    }
}

fn decode_tagged_event<T: Serialize>(
    event: &T,
) -> Result<(String, serde_json::Value), serde_json::Error> {
    #[derive(serde::Deserialize)]
    struct TaggedEvent {
        name: String,
        #[serde(default)]
        payload: serde_json::Value,
    }

    let value = serde_json::to_value(event)?;
    let tagged: TaggedEvent = serde_json::from_value(value)?;

    Ok((tagged.name, tagged.payload))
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
