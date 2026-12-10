mod rpc;

pub use canopy_protocol::rpc::{PluginStatus, RpcCode, RpcError, RpcRequest, RpcResponse};
use dioxus::prelude::*;
pub use rpc::{PluginConnectError, PluginRpcClient};
use uuid::Uuid;

/// Read the connected [`PluginRpcClient`] from Dioxus context and convert it into a typed client.
pub fn use_client<C: From<PluginRpcClient>>() -> C {
    C::from(use_context::<PluginRpcClient>())
}

/// Launch a plugin after connecting to the top-level main host.
///
/// Components can access the connected client with
/// `use_context::<PluginRpcClient>()`.
pub fn launch(app: fn() -> Element) {
    dioxus::logger::initialize_default();

    wasm_bindgen_futures::spawn_local(async move {
        let plugin_window = web_sys::window().expect("Plugin must be launched from a valid window");

        let host_window = plugin_window
            .top()
            .expect("failed to access main host window")
            .expect("plugin must have a main host window");

        let plugin_id: Uuid = plugin_window
            .location()
            .hash()
            .expect("unable to access plugin window location")
            .trim_start_matches("#")
            .parse()
            .expect("invalid plugin identifier found");

        // The host serves the plugin document on the same HTTP origin as the app.
        let host_origin = plugin_window
            .location()
            .origin()
            .expect("failed to read host origin");

        let upstream_connection = PluginRpcClient::connect(plugin_id, host_origin, host_window)
            .await
            .expect("failed to connect plugin to main host");

        LaunchBuilder::new()
            .with_context(upstream_connection)
            .launch(app);
    });
}
