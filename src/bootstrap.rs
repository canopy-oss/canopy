use anyhow::anyhow;
use canopy_plugin::web::rpc::PluginInboundRequestHandler;
use canopy_rpc::{CanopyRpcHandler, RpcError, RpcOutboundConnection, RpcRequest, RpcResponse};

use dioxus::prelude::*;

/// Sends host requests to a plugin instance using the HTTP server-function endpoint.
#[derive(Clone)]
pub struct HostRequestBus {}

impl RpcOutboundConnection for HostRequestBus {
    async fn send_request(
        &self,
        connection_id: &str,
        request: RpcRequest,
    ) -> Result<RpcResponse, RpcError> {
        crate::routes::rpc::request(connection_id.to_string(), request)
            .await
            .map_err(|error| RpcError::Transport(anyhow!(error.to_string())))
    }
}

pub(crate) fn start_host_rpc() {
    let window = web_sys::window().expect("app must be launched from a valid window");
    let host_rpc_client = CanopyRpcHandler::new(HostRequestBus {});

    let inbound_rpc_requests = PluginInboundRequestHandler::listen(window)
        .expect("failed to initialize plugin rpc request handler");

    host_rpc_client
        .accept_connection(inbound_rpc_requests)
        .expect("failed to connect inbound rpc connection to request handler");
}

pub fn launch(app: fn() -> Element) {
    dioxus::logger::initialize_default();

    LaunchBuilder::new().launch(app);
}
