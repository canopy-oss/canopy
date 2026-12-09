use std::{
    collections::HashMap,
    sync::{Arc, Mutex, atomic::AtomicBool},
};

use canopy_protocol::rpc::{RpcError, RpcRequest, RpcResponse};
use futures::{
    StreamExt,
    channel::{mpsc, oneshot},
};
use tracing::warn;
use uuid::Uuid;
use web_sys::{
    MessageEvent, MessagePort, Window,
    wasm_bindgen::{JsCast, closure::Closure},
};

use crate::wire::{PluginConnectionEstablish, PluginConnectionOpen, transport_error};

/// Request received from a mounted plugin iframe.
pub struct InboundRpcRequest {
    pub connection_id: String,
    pub request: RpcRequest,
}

/// Outbound RPC transport used by [`CanopyRpcHandler`].
#[allow(async_fn_in_trait)]
pub trait RpcOutboundConnection: 'static + Sync + Send {
    async fn send_request(
        &self,
        connection_id: &str,
        data: RpcRequest,
    ) -> Result<RpcResponse, RpcError>;
}

/// Inbound RPC request stream consumed by [`CanopyRpcHandler`].
#[allow(async_fn_in_trait)]
pub trait RpcInboundConnection: 'static + Sync + Send {
    async fn next_request(&mut self) -> Option<(InboundRpcRequest, oneshot::Sender<RpcResponse>)>;
}

/// Host-side listener that accepts plugin `MessagePort` handshakes and yields RPC requests.
pub struct PluginInboundRequestHandler {
    request_receiver: mpsc::UnboundedReceiver<(InboundRpcRequest, oneshot::Sender<RpcResponse>)>,
}

impl PluginInboundRequestHandler {
    /// Listen on `window` for plugin RPC connection handshakes.
    pub fn listen(window: Window) -> Result<Self, RpcError> {
        let (sender, receiver) = mpsc::unbounded();

        let on_handshake = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            let Ok(request_open) =
                serde_wasm_bindgen::from_value::<PluginConnectionOpen>(event.data())
                    .inspect_err(|e| warn!(?e, "received non-open message"))
            else {
                return;
            };

            let Some(port) = event.ports().get(0).dyn_into::<MessagePort>().ok() else {
                warn!("invalid handshake packet did not contain port");
                return;
            };

            let sender = sender.clone();

            let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
                let Ok(request) = serde_wasm_bindgen::from_value::<RpcRequest>(event.data())
                    .inspect_err(|e| warn!(?e, "unable to parse request"))
                else {
                    return;
                };

                let Some(response_port) = event
                    .target()
                    .and_then(|t| t.dyn_into::<MessagePort>().ok())
                else {
                    warn!("unable to acquire response port for request, dropping");
                    return;
                };

                let (response_sender, response_receiver) = oneshot::channel::<RpcResponse>();

                let inbound_request = InboundRpcRequest {
                    connection_id: request_open.connection_id.to_string(),
                    request,
                };

                if let Err(e) = sender.unbounded_send((inbound_request, response_sender)) {
                    warn!(?e, "failed to send request to request handler");
                }

                wasm_bindgen_futures::spawn_local(async move {
                    let Ok(response) = response_receiver
                        .await
                        .inspect_err(|e| warn!(?e, "no response for request"))
                    else {
                        return;
                    };

                    let Ok(response_value) = serde_wasm_bindgen::to_value(&response)
                        .inspect_err(|e| warn!(?e, "unable to encode response"))
                    else {
                        return;
                    };

                    if let Err(e) = response_port.post_message(&response_value) {
                        warn!(?e, "failed to post response to message port");
                    }
                });
            });

            let complete_handshake = PluginConnectionEstablish {
                connection_id: request_open.connection_id,
                connected: true,
            };

            let Ok(value) = serde_wasm_bindgen::to_value(&complete_handshake) else {
                warn!("unable to convert handshake packet to value, dropping");
                return;
            };

            if let Err(e) = port.post_message(&value) {
                warn!(?e, "failed to post handshake message back to sender");
                return;
            }

            port.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
            on_message.forget();
            port.start();
        });

        window
            .add_event_listener_with_callback("message", on_handshake.as_ref().unchecked_ref())
            .map_err(transport_error)?;

        on_handshake.forget();

        Ok(Self {
            request_receiver: receiver,
        })
    }
}

impl RpcInboundConnection for PluginInboundRequestHandler {
    async fn next_request(&mut self) -> Option<(InboundRpcRequest, oneshot::Sender<RpcResponse>)> {
        self.request_receiver.next().await
    }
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

/// Dispatches inbound plugin RPC requests to an [`RpcOutboundConnection`].
#[derive(Clone)]
pub struct CanopyRpcHandler<O: RpcOutboundConnection + Clone> {
    inbound_connections: Arc<Mutex<HashMap<String, ConnectionLoopHandle>>>,
    outbound_connection: O,
}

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

    /// Serves a single inbound connection until it closes.
    pub async fn serve_connection<I: RpcInboundConnection>(&self, mut connection: I) {
        while let Some((inbound_request, on_complete)) = connection.next_request().await {
            let response = dispatch_request(&self.outbound_connection, inbound_request).await;

            let _ = on_complete.send(response);
        }
    }

    /// Spawns a browser-local loop forwarding requests from `connection` to the outbound bus.
    pub fn accept_connection<I: RpcInboundConnection>(
        &self,
        mut connection: I,
    ) -> Result<(), String> {
        let handle = ConnectionLoopHandle::new();
        let local_handle = handle.clone();
        let outbound = self.outbound_connection.clone();
        let connections_clone = self.inbound_connections.clone();

        let id = Uuid::new_v4().to_string();

        self.inbound_connections
            .lock()
            .unwrap()
            .insert(id.clone(), handle);

        let connection_id = id.clone();

        wasm_bindgen_futures::spawn_local(async move {
            while let Some((inbound_request, on_complete)) = connection.next_request().await {
                if local_handle.is_aborted() {
                    return;
                }

                let outbound = outbound.clone();

                wasm_bindgen_futures::spawn_local(async move {
                    let response = dispatch_request(&outbound, inbound_request).await;

                    let _ = on_complete.send(response);
                });
            }

            connections_clone.lock().unwrap().remove(&connection_id);
        });

        Ok(())
    }
}

async fn dispatch_request<O: RpcOutboundConnection>(
    outbound: &O,
    inbound_request: InboundRpcRequest,
) -> RpcResponse {
    let request_id = inbound_request.request.request_id;

    outbound
        .send_request(&inbound_request.connection_id, inbound_request.request)
        .await
        .unwrap_or_else(|error| RpcResponse {
            request_id,
            code: None,
            data: serde_json::json!({ "error": error.to_string() }),
        })
}
