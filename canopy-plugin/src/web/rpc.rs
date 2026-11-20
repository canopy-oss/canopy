use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use canopy_rpc::{InboundRpcRequest, RpcInboundConnection};

pub use canopy_rpc::{RpcError, RpcRequest, RpcResponse};

use dioxus::core::anyhow;
use futures::{
    StreamExt,
    channel::{self, oneshot},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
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

type ActiveRequestCache = Arc<Mutex<HashMap<Uuid, oneshot::Sender<RpcResponse>>>>;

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
    /// Connect to the main host using the instance ID in the plugin's URL fragment.
    pub async fn connect(
        instance_id: Uuid,
        origin: String,
        host_window: Window,
    ) -> Result<Self, RpcError> {
        let connection_id = instance_id;

        let channel = MessageChannel::new()?;

        let host_response_port = channel.port1();
        let host_receiver_port = channel.port2();

        // Do a handshake between the plugin window and the host window.
        // The plugin window posts a message to the host window letting it
        // know that it wishes to connect and provides a connection id.
        // Then the host responds back with an ack letting the plugin
        // know it is ready to process requests.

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
            &origin,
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

                let _ = request_completion
                    .send(response)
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

    /// Call a named function through the main host and decode its response.
    pub async fn send_request<Req, Resp>(
        &self,
        function: &str,
        request: Req,
    ) -> Result<Resp, RpcError>
    where
        Req: Serialize,
        Resp: DeserializeOwned,
    {
        let request = RpcRequest {
            request_id: Uuid::new_v4(),
            function: function.to_owned(),
            data: serde_json::to_value(&request)?,
        };

        let request_id = request.request_id;
        let response = self.send_envelope(request).await?;

        Self::decode_response(request_id, response)
    }

    async fn send_envelope(&self, request: RpcRequest) -> Result<RpcResponse, RpcError> {
        let message = serde_wasm_bindgen::to_value(&request)?;
        let (sender, receiver) = oneshot::channel();

        self.active_requests
            .lock()
            .unwrap()
            .insert(request.request_id, sender);

        let _pending = PendingRequest {
            request_id: request.request_id,
            active_requests: self.active_requests.clone(),
        };

        self.upstream_connection.post_message(&message)?;

        Ok(receiver.await?)
    }

    fn decode_response<Resp: DeserializeOwned>(
        request_id: Uuid,
        response: RpcResponse,
    ) -> Result<Resp, RpcError> {
        if response.request_id != request_id {
            return Err(RpcError::Transport(anyhow!("RPC response ID mismatch")));
        }

        match response.code {
            Some(200..=299) => Ok(serde_json::from_value(response.data)?),
            Some(code) => Err(RpcError::Remote {
                code,
                message: response.data.to_string(),
            }),
            None => Err(RpcError::Transport(anyhow!(response.data.to_string()))),
        }
    }
}

pub struct PluginInboundRequestHandler {
    request_receiver: channel::mpsc::UnboundedReceiver<(
        InboundRpcRequest,
        channel::oneshot::Sender<RpcResponse>,
    )>,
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

                let inbound_request = InboundRpcRequest {
                    connection_id: request_open.connection_id.to_string(), // FIXME: Secure Handshake stuff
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
    async fn next_request(&mut self) -> Option<(InboundRpcRequest, oneshot::Sender<RpcResponse>)> {
        self.request_receiver.next().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_typed_responses_and_rejects_failures() {
        let request_id = Uuid::from_u128(1);

        for (code, response_id) in [
            (Some(200), request_id),
            (Some(400), request_id),
            (None, request_id),
            (Some(200), Uuid::nil()),
        ] {
            let response = RpcResponse {
                request_id: response_id,
                code,
                data: serde_json::json!("test"),
            };

            let result =
                PluginUpstreamRpcConnection::decode_response::<String>(request_id, response);

            match (code, response_id == request_id) {
                (Some(200), true) => assert_eq!(result.unwrap(), "test"),
                (Some(400), true) => {
                    assert!(matches!(result, Err(RpcError::Remote { code: 400, .. })));
                }
                _ => assert!(matches!(result, Err(RpcError::Transport(_)))),
            }
        }
    }
}
