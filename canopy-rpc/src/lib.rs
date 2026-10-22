use std::{
    collections::HashMap,
    sync::{Arc, Mutex, atomic::AtomicBool},
};

use futures::channel::oneshot;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use uuid::Uuid;
use web_sys::wasm_bindgen::JsValue;

#[derive(Debug, thiserror::Error)]
pub enum RpcError {
    #[error("encoding error: {0}")]
    EncodingError(anyhow::Error),
    #[error("transport error: {0}")]
    Transport(anyhow::Error),
    #[error("request aborted")]
    Canceled,
}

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
    pub data: Value,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct RpcResponse {
    pub request_id: Uuid,
    pub code: Option<u16>,
    pub data: Value,
}

pub trait RequestMiddleware: 'static + Sync + Send {
    fn process(&self, request: RpcRequest) -> Result<RpcRequest, String>;
}

#[allow(async_fn_in_trait)]
pub trait RpcOutboundConnection: 'static + Sync + Send {
    async fn send_request(&self, data: RpcRequest) -> Result<RpcResponse, RpcError>;
}

#[allow(async_fn_in_trait)]
pub trait RpcInboundConnection: 'static + Sync + Send {
    async fn next_request(&mut self) -> Option<(RpcRequest, oneshot::Sender<RpcResponse>)>;
}

#[derive(Clone, Debug)]
struct ConnectionLoopHandle {
    flag: Arc<AtomicBool>,
}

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

impl Drop for ConnectionLoopHandle {
    fn drop(&mut self) {
        self.abort();
    }
}

#[derive(Clone)]
pub struct CanopyRpcHandler<O: RpcOutboundConnection + Clone> {
    inbound_connections: Arc<Mutex<HashMap<String, ConnectionLoopHandle>>>,
    middleware: Vec<Arc<dyn RequestMiddleware>>,
    outbound_connection: O,
}

impl<O> CanopyRpcHandler<O>
where
    O: RpcOutboundConnection + Clone,
{
    pub fn new(outbound_connection: O, middleware: Vec<Arc<dyn RequestMiddleware>>) -> Self {
        Self {
            inbound_connections: Default::default(),
            middleware,
            outbound_connection,
        }
    }

    pub fn accept_connection<I: RpcInboundConnection>(
        &self,
        id: String,
        mut connection: I,
    ) -> Result<(), String> {
        let handle = ConnectionLoopHandle::new();
        let local_handle = handle.clone();

        let outbound = self.outbound_connection.clone();
        let middleware = self.middleware.clone();

        let connections_clone = self.inbound_connections.clone();
        let mut connections = self.inbound_connections.lock().unwrap();
        connections.insert(id.clone(), handle);

        let connection_id = id.clone();

        wasm_bindgen_futures::spawn_local(async move {
            while let Some((mut request, on_complete)) = connection.next_request().await {
                if local_handle.is_aborted() {
                    return;
                }

                // Apply middleware
                for m in &middleware {
                    request = m.process(request).unwrap();
                }

                let outbound = outbound.clone();

                // Spawn the request async and send back the response to the response channel
                wasm_bindgen_futures::spawn_local(async move {
                    let response = outbound.send_request(request).await.unwrap();
                    on_complete.send(response).unwrap();
                });
            }

            connections_clone.lock().unwrap().remove(&connection_id);
        });

        Ok(())
    }

    pub async fn send_request<Req, Resp>(&self, request: Req) -> Result<Resp, RpcError>
    where
        Req: Serialize,
        Resp: DeserializeOwned,
    {
        let rpc_request = RpcRequest {
            request_id: Uuid::new_v4(),
            data: serde_json::to_value(&request)?,
        };

        let response = self.outbound_connection.send_request(rpc_request).await?;
        serde_json::from_value(response.data).map_err(Into::into)
    }
}
