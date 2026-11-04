use canopy_rpc::CanopyRpcHandler;
use dioxus::prelude::*;

pub mod rpc;

use rpc::PluginUpstreamRpcConnection;

/// Shared client for requests sent directly to the main host.
pub type PluginRpcClient = CanopyRpcHandler<PluginUpstreamRpcConnection>;

/// Launch a plugin after connecting to the top-level main host.
///
/// Components can access the connected client with
/// `use_context::<PluginRpcClient>()`.
pub fn launch(app: fn() -> Element) {
    dioxus::logger::initialize_default();

    wasm_bindgen_futures::spawn_local(async move {
        let host_window = web_sys::window()
            .expect("plugin must be launched from a valid window")
            .top()
            .expect("failed to access main host window")
            .expect("plugin must have a main host window");

        let upstream_connection = PluginUpstreamRpcConnection::connect(host_window)
            .await
            .expect("failed to connect plugin to main host");

        let rpc_client = PluginRpcClient::new(upstream_connection);

        LaunchBuilder::new().with_context(rpc_client).launch(app);
    });
}
