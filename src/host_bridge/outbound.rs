use anyhow::anyhow;
use async_trait::async_trait;
use canopy_host_bridge::{RpcError, RpcOutboundConnection, RpcRequest, RpcResponse};
use dioxus::prelude::*;

/// Sends host requests to a plugin instance over the HTTP RPC endpoint.
#[derive(Clone)]
pub struct HostRequestBus {
    session_expired: SyncSignal<bool>,
}

impl HostRequestBus {
    pub fn new(session_expired: SyncSignal<bool>) -> Self {
        Self { session_expired }
    }
}

#[async_trait(?Send)]
impl RpcOutboundConnection for HostRequestBus {
    async fn send_request(
        &self,
        connection_id: &str,
        request: RpcRequest,
    ) -> Result<RpcResponse, RpcError> {
        let mut session_expired = self.session_expired;

        crate::routes::rpc::request(connection_id.to_string(), request)
            .await
            .map_err(|error| {
                if error.status == dioxus::fullstack::StatusCode::UNAUTHORIZED {
                    session_expired.set(true);
                }

                RpcError::Transport(anyhow!(error.to_string()))
            })
    }
}
