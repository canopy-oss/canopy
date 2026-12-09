//! Browser host-to-plugin `MessagePort` bridge (both host and plugin sides).

pub mod host;
pub mod plugin;
mod wire;

pub use canopy_protocol::rpc::{RpcError, RpcRequest, RpcResponse};
pub use host::{
    CanopyRpcHandler, InboundRpcRequest, PluginInboundRequestHandler, RpcInboundConnection,
    RpcOutboundConnection,
};
pub use plugin::PluginUpstreamRpcConnection;
