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

#[cfg(feature = "web")]
mod plugin_instance;

#[cfg(feature = "web")]
pub use plugin_instance::PluginInstance;

#[cfg(feature = "web")]
pub mod web;

#[cfg(feature = "web")]
pub use web::{PluginRpcClient, launch};
