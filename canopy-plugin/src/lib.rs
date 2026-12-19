pub use canopy_plugin_macros::{error, event, parameter, service};
pub use canopy_protocol::rpc::{RpcCode, RpcError};
pub use canopy_protocol::{
    AcpEventSubscription, AcpSessionId, CanopyParameter, ChildCursor, EnumVariantSchema, GroupId,
    MethodDescriptor, NewAgentSession, ParameterSchema, PluginApiManifest, PluginDescription,
    PluginInstanceId, PluginPolicy, UserId,
};

#[doc(hidden)]
pub mod __private {
    #[cfg(feature = "server")]
    pub use crate::server::{decode_args, encode_response, unknown_function_error};
    pub use serde;
    pub use serde_json;

    #[derive(serde::Serialize)]
    pub struct EmptyArgs {}
}

/// Result alias for typed plugin RPC calls and server handlers.
pub type RpcResult<T, E> = Result<T, RpcError<E>>;

/// Maps a plugin domain error to a gRPC-style [`RpcCode`] and serializable status.
pub trait IntoPluginStatus: serde::Serialize + std::fmt::Display {
    fn rpc_code(&self) -> RpcCode;

    #[cfg(feature = "server")]
    fn into_plugin_error(self) -> PluginError
    where
        Self: Sized,
    {
        PluginError::Status(PluginStatus {
            code: self.rpc_code() as u8,
            message: self.to_string(),
            details: serde_json::to_string(&self).ok(),
        })
    }
}

/// Associates a declared service error type with its server and web client error types.
pub trait RpcErrorType {
    type ServerError;
    type ClientError;
}

impl RpcErrorType for anyhow::Error {
    type ServerError = anyhow::Error;
    type ClientError = RpcError;
}

/// Executes a typed web RPC call for a declared service error type.
#[cfg(feature = "web")]
#[allow(async_fn_in_trait)]
pub trait RpcClientCall: RpcErrorType {
    async fn call_rpc<Req, Resp>(
        client: &PluginRpcClient,
        function: &str,
        request: Req,
    ) -> Result<Resp, Self::ClientError>
    where
        Req: serde::Serialize,
        Resp: serde::de::DeserializeOwned;
}

#[cfg(feature = "web")]
impl RpcClientCall for anyhow::Error {
    async fn call_rpc<Req, Resp>(
        client: &PluginRpcClient,
        function: &str,
        request: Req,
    ) -> Result<Resp, Self::ClientError>
    where
        Req: serde::Serialize,
        Resp: serde::de::DeserializeOwned,
    {
        client.send_request(function, request).await
    }
}

#[cfg(feature = "server")]
wit_bindgen::generate!({
    path: "wit/canopy-server-plugin.wit",
    world: "canopy-server-plugin",

    pub_export_macro: true,
    export_macro_name: "canopy_server_plugin",

    default_bindings_module: "canopy_plugin"
});

#[cfg(feature = "server")]
pub use exports::canopy::server_plugin::server_plugin_runtime::Guest as CanopyServerPlugin;
#[cfg(feature = "server")]
pub use exports::canopy::server_plugin::server_plugin_runtime::{
    InvokeResponse, PluginError, PluginEvent, PluginStatus, RequestContext,
};

/// Converts a server handler error into a WIT [`PluginError`].
#[cfg(feature = "server")]
pub trait IntoPluginError {
    fn into_plugin_error(self) -> PluginError;
}

#[cfg(feature = "server")]
pub mod runtime;

#[cfg(feature = "server")]
mod server;

#[cfg(feature = "server")]
pub use runtime::PluginRuntimeService;

#[cfg(feature = "server")]
pub use server::{EmitOptions, RpcContext};

/// Export a type implementing a `#[canopy_plugin::service]` trait as the WASM server plugin.
#[cfg(feature = "server")]
#[macro_export]
macro_rules! export_service {
    ($plugin:ident, $service:path) => {
        impl $crate::CanopyServerPlugin for $plugin {
            fn describe() -> ::std::result::Result<::std::string::String, ::std::string::String> {
                $crate::__private::serde_json::to_string(&<Self as $service>::manifest())
                    .map_err(|error| error.to_string())
            }

            async fn invoke(
                context: $crate::RequestContext,
                name: ::std::string::String,
                args: ::std::string::String,
            ) -> ::std::result::Result<$crate::InvokeResponse, $crate::PluginError> {
                <Self as $service>::dispatch(context, name, args).await
            }
        }

        $crate::canopy_server_plugin!($plugin);
    };
}

#[cfg(feature = "web")]
mod plugin_instance;

#[cfg(feature = "web")]
pub use plugin_instance::PluginInstance;

#[cfg(feature = "web")]
pub mod web;

#[cfg(feature = "web")]
pub use web::{
    Event, HostBusEvent, HostLinkState, PluginConnectError, PluginRpcClient, launch, use_client,
    use_events, use_host_link_state, use_on_host_link_change, use_raw_events,
};

/// Common traits, macros, and types for building Canopy plugins.
pub mod prelude {
    pub use crate::{
        AcpSessionId, CanopyParameter, IntoPluginStatus, RpcCode, RpcError, RpcResult, error,
        event, parameter, service,
    };

    #[cfg(feature = "server")]
    pub use crate::{
        AcpEventSubscription, CanopyServerPlugin, EmitOptions, InvokeResponse, NewAgentSession,
        PluginError, PluginEvent, PluginRuntimeService, PluginStatus, RequestContext, RpcContext,
        export_service,
    };

    #[cfg(feature = "web")]
    pub use crate::{
        Event, HostBusEvent, HostLinkState, PluginConnectError, PluginInstance, PluginRpcClient,
        launch, use_client, use_events, use_host_link_state, use_on_host_link_change,
        use_raw_events,
    };
}
