//! Host-side RPC bridge routing inbound plugin requests to an outbound transport.

mod event_bus;
mod handler;

use async_trait::async_trait;
pub use canopy_protocol::rpc::{PluginStatus, RpcCode, RpcError, RpcRequest, RpcResponse};
pub use event_bus::{EventBusError, HostBusEvent, HostLinkState};
use futures::channel::oneshot;
pub use handler::CanopyRpcHandler;
use serde_json::Value;

/// Request received from a mounted plugin connection, paired with its response channel.
pub struct InboundRpcRequest {
    pub connection_id: String,
    pub request: RpcRequest,
    pub respond: oneshot::Sender<Result<Value, RpcError>>,
}

/// Outbound RPC transport used by [`CanopyRpcHandler`].
#[async_trait(?Send)]
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
pub trait RpcOutboundConnection: 'static + Sync + Send {
    async fn send_request(&self, connection_id: &str, data: RpcRequest) -> Result<Value, RpcError>;
}
