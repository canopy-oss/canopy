use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use anyhow::anyhow;
use canopy_protocol::rpc::{
    PluginConnectionEstablish, PluginConnectionOpen, RpcError, RpcRequest, RpcResponse,
};
use futures_channel::oneshot;
use serde::{Serialize, de::DeserializeOwned};
use tracing::{error, info, warn};
use uuid::Uuid;
use web_sys::{
    MessageChannel, MessageEvent, MessagePort, Window,
    js_sys::Array,
    wasm_bindgen::{JsCast, closure::Closure},
};

/// Error returned by a typed plugin RPC call.
#[derive(Debug, thiserror::Error)]
pub enum CallError<E> {
    #[error(transparent)]
    App(E),
    #[error(transparent)]
    Rpc(#[from] RpcError),
}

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
        let connection_id = instance_id;
        let channel = MessageChannel::new().map_err(|error| {
            error!(?error, "failed to create message channel");
            PluginConnectError::ChannelCreationFailed
        })?;
        let host_response_port = channel.port1();
        let host_receiver_port = channel.port2();

        info!(?connection_id, "opening upstream rpc connection");

        let connection_request = PluginConnectionOpen { connection_id };
        let (sender, receiver) = oneshot::channel();

        let on_handshake = Closure::once(move |event: MessageEvent| {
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
        });

        host_response_port.set_onmessage(Some(on_handshake.as_ref().unchecked_ref()));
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

        receiver.await.map_err(|_| PluginConnectError::Canceled)??;

        let active_requests = ActiveRequestCache::default();
        let active_requests_clone = active_requests.clone();

        let on_response = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            let Ok(response) = serde_wasm_bindgen::from_value::<RpcResponse>(event.data()) else {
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

        response.decode(request_id)
    }

    /// Call a named function and decode either `Resp` or a typed plugin application error `Err`.
    pub async fn call<Req, Resp, Err>(
        &self,
        function: &str,
        request: Req,
    ) -> Result<Resp, CallError<Err>>
    where
        Req: Serialize,
        Resp: DeserializeOwned,
        Err: DeserializeOwned,
    {
        match self.send_request(function, request).await {
            Ok(response) => Ok(response),
            Err(RpcError::Plugin(status)) => match status.decode_details::<Err>() {
                Some(Ok(app_error)) => Err(CallError::App(app_error)),
                _ => Err(CallError::Rpc(RpcError::Plugin(status))),
            },
            Err(other) => Err(CallError::Rpc(other)),
        }
    }

    async fn send_envelope(&self, request: RpcRequest) -> Result<RpcResponse, RpcError> {
        let message = serde_wasm_bindgen::to_value(&request)
            .map_err(|error| RpcError::Other(anyhow!("{error}")))?;

        let (sender, receiver) = oneshot::channel();

        self.active_requests
            .lock()
            .unwrap()
            .insert(request.request_id, sender);

        let _pending = PendingRequest {
            request_id: request.request_id,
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
