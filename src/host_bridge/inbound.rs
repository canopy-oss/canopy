use std::{
    pin::Pin,
    task::{Context, Poll},
};

use canopy_host_bridge::{InboundRpcRequest, RpcRequest, RpcResponse};
use canopy_protocol::rpc::{PluginConnectionEstablish, PluginConnectionOpen};
use futures_channel::{mpsc, oneshot};
use futures_util::Stream;
use tracing::warn;
use web_sys::{
    MessageEvent, MessagePort, Window,
    wasm_bindgen::{JsCast, closure::Closure},
};

/// Error returned when registering the host `window` message listener fails.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("failed to attach inbound bridge listener: {0}")]
pub struct InboundBridgeError(String);

/// Host-side listener that accepts plugin `MessagePort` handshakes and yields RPC requests.
pub struct PluginInboundRequestHandler {
    request_receiver: mpsc::UnboundedReceiver<InboundRpcRequest>,
    window: Window,
    on_handshake: Closure<dyn FnMut(MessageEvent)>,
}

impl PluginInboundRequestHandler {
    /// Listen on `window` for plugin RPC connection handshakes.
    pub fn listen(window: Window) -> Result<Self, InboundBridgeError> {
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

                let request_id = request.request_id;
                let (response_sender, response_receiver) = oneshot::channel();

                let inbound_request = InboundRpcRequest {
                    connection_id: request_open.connection_id.to_string(),
                    request,
                    respond: response_sender,
                };

                if let Err(e) = sender.unbounded_send(inbound_request) {
                    warn!(?e, "failed to send request to request handler");
                }

                wasm_bindgen_futures::spawn_local(async move {
                    let Ok(result) = response_receiver
                        .await
                        .inspect_err(|e| warn!(?e, "no response for request"))
                    else {
                        return;
                    };

                    let response = RpcResponse { request_id, result };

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
            .map_err(|value| InboundBridgeError(format!("{value:?}")))?;

        Ok(Self {
            request_receiver: receiver,
            window,
            on_handshake,
        })
    }
}

impl Drop for PluginInboundRequestHandler {
    fn drop(&mut self) {
        let _ = self.window.remove_event_listener_with_callback(
            "message",
            self.on_handshake.as_ref().unchecked_ref(),
        );
    }
}

impl Stream for PluginInboundRequestHandler {
    type Item = InboundRpcRequest;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.request_receiver).poll_next(cx)
    }
}
