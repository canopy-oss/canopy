use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use anyhow::anyhow;
use canopy_protocol::{
    events::HostBusEvent,
    rpc::{
        HostMessage, PluginConnectionEstablish, PluginConnectionOpen, PluginMessage, RpcError,
        RpcRequest, RpcResponse,
    },
};
use futures_channel::{mpsc, oneshot};
use serde::{Serialize, de::DeserializeOwned};
use tracing::{error, info, warn};
use uuid::Uuid;
use web_sys::{
    MessageChannel, MessageEvent, MessagePort, Window,
    js_sys::Array,
    wasm_bindgen::{JsCast, closure::Closure},
};

/// Error returned while establishing the browser `MessagePort` handshake with the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PluginConnectError {
    #[error("failed to create message channel")]
    ChannelCreationFailed,
    #[error("failed to encode handshake request")]
    HandshakeEncodeFailed,
    #[error("failed to post handshake request to host window")]
    HandshakeSendFailed,
    #[error("invalid handshake response from host window")]
    InvalidHandshakeResponse,
    #[error("request to connect plugin rejected by host window")]
    Rejected,
    #[error("plugin handshake canceled")]
    Canceled,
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

/// Plugin-side `MessagePort` client for sending RPC requests to the main host.
#[derive(Clone)]
pub struct PluginRpcClient {
    upstream_connection: MessagePort,
    active_requests: ActiveRequestCache,
}

impl PluginRpcClient {
    /// Connect to the main host using the instance ID in the plugin's URL fragment.
    pub async fn connect(
        instance_id: Uuid,
        origin: String,
        host_window: Window,
    ) -> Result<Self, PluginConnectError> {
        let (client, _events) = Self::connect_with_events(instance_id, origin, host_window).await?;

        Ok(client)
    }

    /// Connect to the main host and return both the RPC client and host bus event receiver.
    pub async fn connect_with_events(
        instance_id: Uuid,
        origin: String,
        host_window: Window,
    ) -> Result<(Self, mpsc::UnboundedReceiver<HostBusEvent>), PluginConnectError> {
        let connection_id = instance_id;

        let channel = MessageChannel::new().map_err(|error| {
            error!(?error, "failed to create message channel");
            PluginConnectError::ChannelCreationFailed
        })?;

        let host_response_port = channel.port1();
        let host_receiver_port = channel.port2();

        info!(?connection_id, "opening upstream connection");

        let connection_request = PluginConnectionOpen { connection_id };
        let (handshake_tx, handshake_rx) = oneshot::channel();
        let (event_tx, event_rx) = mpsc::unbounded();
        let active_requests = ActiveRequestCache::default();
        let active_requests_clone = active_requests.clone();
        let mut handshake_sender = Some(handshake_tx);

        let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            if let Some(sender) = handshake_sender.take() {
                let Ok(establish) =
                    serde_wasm_bindgen::from_value::<PluginConnectionEstablish>(event.data())
                else {
                    let _ = sender
                        .send(Err(PluginConnectError::InvalidHandshakeResponse))
                        .inspect_err(|e| {
                            error!(?e, "failed to report plugin load status");
                        });

                    return;
                };

                if establish.connection_id != connection_id {
                    warn!(
                        ?connection_id,
                        ?establish.connection_id,
                        "ignoring handshake for mismatched connection id"
                    );

                    handshake_sender = Some(sender);
                    return;
                }

                if establish.connected {
                    let _ = sender.send(Ok(())).inspect_err(|e| {
                        error!(?e, "failed to report plugin load status");
                    });
                } else {
                    let _ = sender
                        .send(Err(PluginConnectError::Rejected))
                        .inspect_err(|e| {
                            error!(?e, "failed to report rejected plugin load status");
                        });
                }

                return;
            }

            let Ok(message) = serde_wasm_bindgen::from_value::<HostMessage>(event.data()) else {
                warn!("unable to decode host message from host");
                return;
            };

            match message {
                HostMessage::RpcResponse(response) => {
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
                }

                HostMessage::BusEvent(bus_event) => {
                    let _ = event_tx.unbounded_send(bus_event);
                }
            }
        });

        host_response_port.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        on_message.forget();
        host_response_port.start();

        let transfer_array = Array::new();
        transfer_array.push(&host_receiver_port);

        let handshake_message =
            serde_wasm_bindgen::to_value(&connection_request).map_err(|error| {
                error!(?error, "failed to encode handshake request");
                PluginConnectError::HandshakeEncodeFailed
            })?;

        // TODO: Include a host-issued handshake secret via the URL fragment.
        host_window
            .post_message_with_transfer(&handshake_message, &origin, &transfer_array)
            .map_err(|error| {
                error!(?error, "failed to post handshake request to host window");
                PluginConnectError::HandshakeSendFailed
            })?;

        handshake_rx
            .await
            .map_err(|_| PluginConnectError::Canceled)??;

        let client = Self {
            upstream_connection: host_response_port,
            active_requests,
        };

        Ok((client, event_rx))
    }

    /// Notify the host that this plugin instance is unloading.
    pub fn close(&self) {
        let Ok(message) = serde_wasm_bindgen::to_value(&PluginMessage::Close) else {
            return;
        };

        let _ = self.upstream_connection.post_message(&message);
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

        response.decode(request_id)
    }

    /// Call a named function and decode either `Resp` or a typed plugin application error `Err`.
    pub async fn call<Req, Resp, Err>(
        &self,
        function: &str,
        request: Req,
    ) -> Result<Resp, RpcError<Err>>
    where
        Req: Serialize,
        Resp: DeserializeOwned,
        Err: DeserializeOwned,
    {
        match self.send_request(function, request).await {
            Ok(response) => Ok(response),
            Err(RpcError::Plugin(status)) => match status.decode_details::<Err>() {
                Some(Ok(app_error)) => Err(RpcError::Plugin(app_error)),
                _ => Err(RpcError::Other(status.into())),
            },
            Err(RpcError::Other(other)) => Err(RpcError::Other(other)),
        }
    }

    async fn send_envelope(&self, request: RpcRequest) -> Result<RpcResponse, RpcError> {
        let request_id = request.request_id;
        let envelope = PluginMessage::RpcRequest(request);

        let message = serde_wasm_bindgen::to_value(&envelope)
            .map_err(|error| RpcError::Other(anyhow!("{error}")))?;

        let (sender, receiver) = oneshot::channel();

        self.active_requests
            .lock()
            .unwrap()
            .insert(request_id, sender);

        let _pending = PendingRequest {
            request_id,
            active_requests: self.active_requests.clone(),
        };

        self.upstream_connection
            .post_message(&message)
            .map_err(|value| RpcError::Other(anyhow!("{value:?}")))?;

        receiver
            .await
            .map_err(|_| RpcError::Other(anyhow!("host proxy request aborted")))
    }
}
