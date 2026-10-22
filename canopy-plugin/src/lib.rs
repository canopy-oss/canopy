wit_bindgen::generate!({
    path: "wit/canopy-server-plugin.wit",
    world: "canopy-server-plugin",

    pub_export_macro: true,
    export_macro_name: "canopy_server_plugin",

    default_bindings_module: "canopy_server_plugin"
});

pub use exports::canopy::server_plugin::server_plugin_runtime::Guest as CanopyServerPlugin;

#[cfg(feature = "web")]
pub mod web;

#[cfg(feature = "web")]
pub use web::{PluginRpcClient, launch};
