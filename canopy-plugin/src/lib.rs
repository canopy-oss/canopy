#[cfg(feature = "server")]
wit_bindgen::generate!({
    path: "wit/canopy-server-plugin.wit",
    world: "canopy-server-plugin",

    pub_export_macro: true,
    export_macro_name: "canopy_server_plugin",

    default_bindings_module: "canopy_plugin"
});

#[cfg(feature = "server")]
pub use canopy_protocol::rpc::RpcCode;
#[cfg(feature = "server")]
pub use exports::canopy::server_plugin::server_plugin_runtime::Guest as CanopyServerPlugin;
#[cfg(feature = "server")]
pub use exports::canopy::server_plugin::server_plugin_runtime::{
    InvokeResponse, PluginError, PluginEvent, PluginStatus, RequestContext,
};

/// Converts a plugin domain error into a WIT [`PluginError::Status`].
#[cfg(feature = "server")]
pub trait IntoPluginStatus: serde::Serialize + std::fmt::Display {
    fn rpc_code(&self) -> RpcCode;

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

#[cfg(feature = "web")]
mod plugin_instance;

#[cfg(feature = "web")]
pub use plugin_instance::PluginInstance;

#[cfg(feature = "web")]
pub mod web;

#[cfg(feature = "web")]
pub use web::{CallError, PluginConnectError, PluginRpcClient, launch};
