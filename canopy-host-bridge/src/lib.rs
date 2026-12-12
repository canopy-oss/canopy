//! Host-side RPC bridge routing inbound plugin requests to an outbound transport.

mod event_bus;
mod handler;

use async_trait::async_trait;
pub use canopy_protocol::{
    PluginInstanceId,
    events::{HostBusEvent, HostLinkState},
    rpc::{PluginStatus, RpcCode, RpcError, RpcRequest, RpcResponse},
};
pub use event_bus::EventBusError;
use futures::channel::{mpsc, oneshot};
pub use handler::PluginHostBridge;
use serde_json::Value;

/// Request received from a mounted plugin connection, paired with its response channel.
pub struct InboundRpcRequest {
    pub connection_id: String,
    pub request: RpcRequest,
    pub respond: oneshot::Sender<Result<Value, RpcError>>,
}

/// Inbound event produced by a mounted plugin transport.
pub enum HostBridgeEvent {
    RpcRequest(InboundRpcRequest),
    PluginConnected {
        instance_id: PluginInstanceId,
        event_sender: mpsc::UnboundedSender<HostBusEvent>,
    },
    PluginDisconnected {
        instance_id: PluginInstanceId,
    },
}

/// Outbound RPC transport used by [`PluginHostBridge`].
#[async_trait(?Send)]
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
pub trait OutboundConnection: 'static + Sync + Send {
    async fn send_request(&self, connection_id: &str, data: RpcRequest) -> Result<Value, RpcError>;
}
