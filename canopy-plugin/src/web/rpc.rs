use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use canopy_rpc::{RpcInboundConnection, RpcOutboundConnection};

pub use canopy_rpc::{RpcError, RpcRequest, RpcResponse};

use dioxus::core::anyhow;
use futures::{
    StreamExt,
    channel::{self, oneshot},
};
use serde::{Deserialize, Serialize};
use tracing::{error, info, warn};
use uuid::Uuid;
use web_sys::{
    MessageChannel, MessageEvent, MessagePort, Window,
    js_sys::Array,
    wasm_bindgen::{JsCast, closure::Closure},
};

#[derive(Serialize, Deserialize)]
struct PluginConnectionOpen {
    connection_id: Uuid,
}

#[derive(Serialize, Deserialize)]
struct PluginConnectionEstablish {
    connection_id: Uuid,
    connected: bool,
}

type ActiveRequestCache = Arc<Mutex<HashMap<Uuid, oneshot::Sender<Result<RpcResponse, RpcError>>>>>;

struct PendingRequest {
    request_id: Uuid,
    active_requests: ActiveRequestCache,
}

impl Drop for PendingRequest {
    fn drop(&mut self) {
        self.active_requests
            .lock()
            .unwrap()
            .remove(&self.request_id);
    }
}

#[derive(Clone)]
pub struct PluginUpstreamRpcConnection {
    upstream_connection: MessagePort,
    active_requests: ActiveRequestCache,
}

impl PluginUpstreamRpcConnection {
    /// Implements a handshake between a plugin sitting in an iFrame and the main host over a
    /// message channel.
    pub async fn connect(host_window: Window) -> Result<Self, RpcError> {
        let channel = MessageChannel::new()?;

        let host_response_port = channel.port1();
        let host_receiver_port = channel.port2();

        // Do a handshake between the plugin window and the host window.
        // The plugin window posts a message to the host window letting it
        // know that it wishes to connect and provides a connection id.
        // Then the host responds back with an ack letting the plugin
        // know it is ready to process requests.

        let connection_id = Uuid::new_v4();

        info!(?connection_id, "opening upstream rpc connection");

        let connection_request = PluginConnectionOpen { connection_id };

        let (sender, receiver) = futures::channel::oneshot::channel();

        let on_handshake = Closure::once(move |event: web_sys::MessageEvent| {
            let Ok(establish) =
                serde_wasm_bindgen::from_value::<PluginConnectionEstablish>(event.data())
            else {
                let _ = sender.send(Err(RpcError::Canceled)).inspect_err(|e| {
                    error!(?e, "failed to report plugin load status");
                });

                return;
            };

            if establish.connection_id != connection_id {
                warn!(
                    ?connection_id,
                    ?establish.connection_id, "ignoring handshake for mismatched connection id"
                );

                return;
            }

            if establish.connected {
                let _ = sender.send(Ok(())).inspect_err(|e| {
                    error!(?e, "failed to report errored plugin load status");
                });
            } else {
                let _ = sender
                    .send(Err(RpcError::Transport(anyhow!(
                        "request to connect plugin rejected by host window"
                    ))))
                    .inspect_err(|e| {
                        error!(?e, "failed to report connected plugin load status");
                    });
            }
        });

        // Start waiting for the response before sending the request so we are ready.
        host_response_port.set_onmessage(Some(on_handshake.as_ref().unchecked_ref()));
        host_response_port.start();

        let transfer_array = Array::new();
        transfer_array.push(&host_receiver_port);

        // Post the request to the host to let it know we want to connect.
        // TODO: In the future this should include some sort of secret provided via the
        // URL by the host.
        host_window.post_message_with_transfer(
            &serde_wasm_bindgen::to_value(&connection_request)?,
            "*",
            &transfer_array,
        )?;

        receiver.await??;

        let active_requests = ActiveRequestCache::default();
        let active_requests_clone = active_requests.clone();

        let on_response =
            Closure::<dyn FnMut(MessageEvent)>::new(move |event: web_sys::MessageEvent| {
                let Ok(response) = serde_wasm_bindgen::from_value::<RpcResponse>(event.data())
                else {
                    warn!("unable to decode rpc response from host");
                    return;
                };

                let Some(request_completion) = active_requests_clone
                    .lock()
                    .unwrap()
                    .remove(&response.request_id)
                else {
                    warn!("unable to find request in cache, dropping response");
                    return;
                };

                let res = if response.code.is_none() {
                    Err(RpcError::Transport(anyhow!(response.data.to_string())))
                } else {
                    Ok(response)
                };

                let _ = request_completion
                    .send(res)
                    .inspect_err(|e| warn!(?e, "unable to complete request"));
            });

        // Set up connection handling for our message port
        host_response_port.set_onmessage(Some(on_response.as_ref().unchecked_ref()));
        on_response.forget();

        Ok(Self {
            upstream_connection: host_response_port,
            active_requests,
        })
    }
}

impl RpcOutboundConnection for PluginUpstreamRpcConnection {
    async fn send_request(&self, data: RpcRequest) -> Result<RpcResponse, RpcError> {
        let request = serde_wasm_bindgen::to_value(&data)?;
        let (sender, receiver) = oneshot::channel();

        self.active_requests
            .lock()
            .unwrap()
            .insert(data.request_id, sender);
        let _pending = PendingRequest {
            request_id: data.request_id,
            active_requests: self.active_requests.clone(),
        };

        self.upstream_connection.post_message(&request)?;

        receiver.await?
    }
}

pub struct PluginInboundRequestHandler {
    request_receiver:
        channel::mpsc::UnboundedReceiver<(RpcRequest, channel::oneshot::Sender<RpcResponse>)>,
}

impl PluginInboundRequestHandler {
    pub fn listen(window: Window) -> Result<Self, RpcError> {
        let (sender, receiver) = channel::mpsc::unbounded();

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

                let (response_sender, response_receiver) =
                    channel::oneshot::channel::<RpcResponse>();

                if let Err(e) = sender.unbounded_send((request, response_sender)) {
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
                        warn!(?e, "failed to post response to message port")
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

        // Start waiting for the response before sending the request so we are ready.
        window
            .add_event_listener_with_callback("message", on_handshake.as_ref().unchecked_ref())?;

        on_handshake.forget();

        Ok(Self {
            request_receiver: receiver,
        })
    }
}

impl RpcInboundConnection for PluginInboundRequestHandler {
    async fn next_request(&mut self) -> Option<(RpcRequest, oneshot::Sender<RpcResponse>)> {
        self.request_receiver.next().await
    }
}
