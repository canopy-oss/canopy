use anyhow::anyhow;
use canopy_plugin::web::rpc::PluginInboundRequestHandler;
use canopy_rpc::{
    CanopyRpcHandler, RpcError, RpcInboundConnection, RpcOutboundConnection, RpcRequest,
    RpcResponse,
};

use dioxus::prelude::*;

/// Sends host requests to the backend using the HTTP server-function endpoint.
#[derive(Clone)]
pub struct HostRequestBus;

impl RpcOutboundConnection for HostRequestBus {
    async fn send_request(&self, request: RpcRequest) -> Result<RpcResponse, RpcError> {
        let data = serde_json::to_value(&request)?;

        crate::routes::rpc::request(data)
            .await
            .map_err(|error| RpcError::Transport(anyhow!(error.to_string())))
            .and_then(|v| serde_json::from_value(v).map_err(Into::into))
            .map(|value| RpcResponse {
                request_id: request.request_id,
                code: Some(200),
                data: value,
            })
    }
}

pub fn launch(app: fn() -> Element) {
    let window = web_sys::window().expect("app must be launched from a valid window");

    let host_rpc_client = CanopyRpcHandler::new(HostRequestBus, Default::default());

    let inbound_rpc_request_connection = PluginInboundRequestHandler::listen(window)
        .expect("failed to initialize plugin rpc request handler");

    host_rpc_client
        .accept_connection("canopy-host".to_string(), inbound_rpc_request_connection)
        .expect("failed to connect inbound rpc connection to request handler");

    let host_rpc_inbound = LaunchBuilder::new()
        .with_context(host_rpc_client)
        .launch(app);
}
