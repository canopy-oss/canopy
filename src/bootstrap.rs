use anyhow::anyhow;
use canopy_plugin::web::rpc::PluginInboundRequestHandler;
use canopy_rpc::{CanopyRpcHandler, RpcError, RpcOutboundConnection, RpcRequest, RpcResponse};

use dioxus::prelude::*;

/// Sends host requests to the backend using the HTTP server-function endpoint.
#[derive(Clone)]
pub struct HostRequestBus {
    pub instance_id: Option<String>,
}

impl RpcOutboundConnection for HostRequestBus {
    async fn send_request(&self, request: RpcRequest) -> Result<RpcResponse, RpcError> {
        let instance_id = match &self.instance_id {
            Some(id) => id.clone(),
            None => crate::routes::runtime::root()
                .await
                .map_err(|error| RpcError::Transport(anyhow!(error.to_string())))?
                .instance_id
                .ok_or_else(|| {
                    RpcError::Transport(anyhow!(
                        "Select a plugin instance before sending RPC requests"
                    ))
                })?,
        };

        crate::routes::rpc::request(instance_id, request)
            .await
            .map_err(|error| RpcError::Transport(anyhow!(error.to_string())))
    }
}

pub fn launch(app: fn() -> Element) {
    dioxus::logger::initialize_default();

    let window = web_sys::window().expect("app must be launched from a valid window");

    let query =
        web_sys::UrlSearchParams::new_with_str(&window.location().search().unwrap_or_default())
            .expect("valid host query parameters");

    let host_rpc_client = CanopyRpcHandler::new(HostRequestBus {
        instance_id: query.get("instance_id"),
    });

    let inbound_rpc_request_connection = PluginInboundRequestHandler::listen(window)
        .expect("failed to initialize plugin rpc request handler");

    host_rpc_client
        .accept_connection("canopy-host".to_string(), inbound_rpc_request_connection)
        .expect("failed to connect inbound rpc connection to request handler");

    LaunchBuilder::new()
        .with_context(host_rpc_client)
        .launch(app);
}
