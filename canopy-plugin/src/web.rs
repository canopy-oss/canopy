use canopy_rpc::CanopyRpcHandler;
use dioxus::prelude::*;

pub mod rpc;

use rpc::{PluginInboundRequestHandler, PluginUpstreamRpcConnection};
use uuid::Uuid;

/// Shared RPC handler for plugin requests and requests from hosted sub-plugins.
pub type PluginRpcClient = CanopyRpcHandler<PluginUpstreamRpcConnection>;

/// Launch a plugin after connecting to its parent and installing its child listener.
///
/// Components can access the connected client with
/// `use_context::<PluginRpcClient>()`.
pub fn launch(app: fn() -> Element) {
    dioxus::logger::initialize_default();

    let plugin_id = Uuid::new_v4();
    info!(?plugin_id, "launching plugin");

    wasm_bindgen_futures::spawn_local(async move {
        let window = web_sys::window().expect("plugin must be launched from a valid window");

        let parent_window = window
            .parent()
            .expect("failed to access plugin parent window")
            .expect("plugin must have a parent window");

        let upstream_connection = PluginUpstreamRpcConnection::connect(parent_window)
            .await
            .expect("failed to connect plugin to parent");

        let rpc_client = PluginRpcClient::new(upstream_connection, Default::default());

        let inbound_connection = PluginInboundRequestHandler::listen(window)
            .expect("failed to initialize child plugin rpc request handler");

        rpc_client
            .accept_connection(format!("{}#children", plugin_id), inbound_connection)
            .expect("failed to connect child plugin requests to rpc handler");

        LaunchBuilder::new().with_context(rpc_client).launch(app);
    });
}
