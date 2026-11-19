use anyhow::anyhow;
use canopy_plugin::web::rpc::PluginInboundRequestHandler;
use canopy_rpc::{CanopyRpcHandler, RpcError, RpcOutboundConnection, RpcRequest, RpcResponse};

use dioxus::prelude::*;

/// Sends host requests to a plugin instance using the HTTP server-function endpoint.
#[derive(Clone)]
pub struct HostRequestBus {
    pub instance_id: String,
}

impl RpcOutboundConnection for HostRequestBus {
    async fn send_request(&self, request: RpcRequest) -> Result<RpcResponse, RpcError> {
        crate::routes::rpc::request(self.instance_id.clone(), request)
            .await
            .map_err(|error| RpcError::Transport(anyhow!(error.to_string())))
    }
}

pub(crate) fn start_host_rpc(instance_id: String) {
    let window = web_sys::window().expect("app must be launched from a valid window");
    let host_rpc_client = CanopyRpcHandler::new(HostRequestBus { instance_id });

    let inbound_rpc_requests = PluginInboundRequestHandler::listen(window)
        .expect("failed to initialize plugin rpc request handler");

    host_rpc_client
        .accept_connection("canopy-host".to_string(), inbound_rpc_requests)
        .expect("failed to connect inbound rpc connection to request handler");
}

pub fn launch(app: fn() -> Element) {
    dioxus::logger::initialize_default();

    LaunchBuilder::new().launch(app);
}
