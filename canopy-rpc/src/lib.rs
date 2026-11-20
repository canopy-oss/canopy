#[cfg(feature = "web")]
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, atomic::AtomicBool},
};

use futures::channel::oneshot;
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;
#[cfg(feature = "web")]
use web_sys::wasm_bindgen::JsValue;

#[derive(Debug, thiserror::Error)]
pub enum RpcError {
    #[error("encoding error: {0}")]
    EncodingError(anyhow::Error),
    #[error("transport error: {0}")]
    Transport(anyhow::Error),
    #[error("request aborted")]
    Canceled,
    #[error("RPC failed ({code}): {message}")]
    Remote { code: u16, message: String },
}

#[cfg(feature = "web")]
impl From<serde_wasm_bindgen::Error> for RpcError {
    fn from(value: serde_wasm_bindgen::Error) -> Self {
        Self::EncodingError(value.into())
    }
}

impl From<serde_json::Error> for RpcError {
    fn from(value: serde_json::Error) -> Self {
        Self::EncodingError(value.into())
    }
}

#[cfg(feature = "web")]
impl From<JsValue> for RpcError {
    fn from(value: JsValue) -> Self {
        Self::Transport(anyhow::anyhow!(format!("{value:?}")))
    }
}

impl From<oneshot::Canceled> for RpcError {
    fn from(_: oneshot::Canceled) -> Self {
        Self::Canceled
    }
}

/// Envelope used by transports that multiplex requests over a message channel.
#[derive(Debug, Serialize, serde::Deserialize)]
pub struct RpcRequest {
    pub request_id: Uuid,
    pub function: String,
    pub data: Value,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct RpcResponse {
    pub request_id: Uuid,
    pub code: Option<u16>,
    pub data: Value,
}

#[allow(async_fn_in_trait)]
pub trait RpcOutboundConnection: 'static + Sync + Send {
    async fn send_request(
        &self,
        connection_id: &str,
        data: RpcRequest,
    ) -> Result<RpcResponse, RpcError>;
}

pub struct InboundRpcRequest {
    pub connection_id: String,
    pub request: RpcRequest,
}

#[allow(async_fn_in_trait)]
pub trait RpcInboundConnection: 'static + Sync + Send {
    async fn next_request(&mut self) -> Option<(InboundRpcRequest, oneshot::Sender<RpcResponse>)>;
}

#[cfg(feature = "web")]
#[derive(Clone, Debug)]
struct ConnectionLoopHandle {
    flag: Arc<AtomicBool>,
}

#[cfg(feature = "web")]
impl ConnectionLoopHandle {
    fn new() -> Self {
        Self {
            flag: Arc::new(AtomicBool::new(false)),
        }
    }

    fn abort(&self) {
        self.flag.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    fn is_aborted(&self) -> bool {
        self.flag.load(std::sync::atomic::Ordering::Relaxed)
    }
}

#[cfg(feature = "web")]
impl Drop for ConnectionLoopHandle {
    fn drop(&mut self) {
        self.abort();
    }
}

#[cfg(feature = "web")]
#[derive(Clone)]
pub struct CanopyRpcHandler<O: RpcOutboundConnection + Clone> {
    inbound_connections: Arc<Mutex<HashMap<String, ConnectionLoopHandle>>>,
    outbound_connection: O,
}

#[cfg(feature = "web")]
impl<O> CanopyRpcHandler<O>
where
    O: RpcOutboundConnection + Clone,
{
    pub fn new(outbound_connection: O) -> Self {
        Self {
            inbound_connections: Default::default(),
            outbound_connection,
        }
    }

    pub fn accept_connection<I: RpcInboundConnection>(
        &self,
        mut connection: I,
    ) -> Result<(), String> {
        let handle = ConnectionLoopHandle::new();
        let local_handle = handle.clone();

        let outbound = self.outbound_connection.clone();

        let connections_clone = self.inbound_connections.clone();

        let mut connections = self.inbound_connections.lock().unwrap();

        let id = Uuid::new_v4().to_string();

        connections.insert(id.clone(), handle);

        let connection_id = id.clone();

        wasm_bindgen_futures::spawn_local(async move {
            while let Some((inbound_request, on_complete)) = connection.next_request().await {
                if local_handle.is_aborted() {
                    return;
                }

                let outbound = outbound.clone();

                // Spawn the request async and send back the response to the response channel
                wasm_bindgen_futures::spawn_local(async move {
                    let request_id = inbound_request.request.request_id;

                    let response = outbound
                        .send_request(&inbound_request.connection_id, inbound_request.request)
                        .await
                        .unwrap_or_else(|error| RpcResponse {
                            request_id,
                            code: None,
                            data: serde_json::json!({ "error": error.to_string() }),
                        });

                    let _ = on_complete.send(response);
                });
            }

            connections_clone.lock().unwrap().remove(&connection_id);
        });

        Ok(())
    }
}
