use anyhow::anyhow;
use canopy_plugin::web::rpc::PluginInboundRequestHandler;
use canopy_rpc::{CanopyRpcHandler, RpcError, RpcOutboundConnection, RpcRequest, RpcResponse};
use dioxus::prelude::*;
use futures_util::StreamExt;
use gloo_net::websocket::{Message, futures::WebSocket};
use gloo_timers::future::TimeoutFuture;

/// Initial delay before reconnecting the event WebSocket.
const INITIAL_RECONNECT_DELAY_MS: u32 = 1_000;

/// Maximum delay between event WebSocket reconnect attempts.
const MAX_RECONNECT_DELAY_MS: u32 = 30_000;

/// Sends host requests to a plugin instance over the HTTP RPC endpoint.
#[derive(Clone)]
pub struct HostRequestBus {
    session_expired: SyncSignal<bool>,
}

impl HostRequestBus {
    pub fn new(session_expired: SyncSignal<bool>) -> Self {
        Self { session_expired }
    }
}

impl RpcOutboundConnection for HostRequestBus {
    async fn send_request(
        &self,
        connection_id: &str,
        request: RpcRequest,
    ) -> Result<RpcResponse, RpcError> {
        let mut session_expired = self.session_expired;

        crate::routes::rpc::request(connection_id.to_string(), request)
            .await
            .map_err(|error| {
                if error.status == dioxus::fullstack::StatusCode::UNAUTHORIZED {
                    session_expired.set(true);
                }

                RpcError::Transport(anyhow!(error.to_string()))
            })
    }
}

pub(crate) fn start_host_rpc(session_expired: SyncSignal<bool>) {
    let window = web_sys::window().expect("app must be launched from a valid window");
    let host_rpc_client = CanopyRpcHandler::new(HostRequestBus::new(session_expired));

    let inbound_rpc_requests = PluginInboundRequestHandler::listen(window)
        .expect("failed to initialize plugin rpc request handler");

    host_rpc_client
        .accept_connection(inbound_rpc_requests)
        .expect("failed to connect inbound rpc connection to request handler");
}

fn events_websocket_url() -> String {
    let location = web_sys::window()
        .expect("app must be launched from a valid window")
        .location();

    let protocol = location.protocol().expect("window location protocol");
    let host = location.host().expect("window location host");

    let scheme = match protocol.as_str() {
        "https:" => "wss",
        _ => "ws",
    };

    format!("{scheme}://{host}/api/events")
}

/// Maintains the authenticated event WebSocket connection and logs incoming messages.
pub(crate) async fn run_event_stream(mut session_expired: SyncSignal<bool>) {
    let url = events_websocket_url();
    let mut backoff_ms = INITIAL_RECONNECT_DELAY_MS;

    loop {
        let mut received_message = false;

        match WebSocket::open(&url) {
            Ok(mut socket) => {
                while let Some(item) = socket.next().await {
                    match item {
                        Ok(Message::Text(text)) => {
                            if !received_message {
                                received_message = true;
                                backoff_ms = INITIAL_RECONNECT_DELAY_MS;
                            }

                            tracing::info!(message = %text, "received event message");
                        }

                        Ok(Message::Bytes(bytes)) => {
                            if !received_message {
                                received_message = true;
                                backoff_ms = INITIAL_RECONNECT_DELAY_MS;
                            }

                            tracing::info!(bytes = bytes.len(), "received binary event message");
                        }

                        Err(error) => {
                            tracing::warn!(?error, "event stream disconnected");
                            break;
                        }
                    }
                }
            }

            Err(error) => {
                tracing::warn!(?error, "failed to open event stream");
            }
        }

        if !received_message
            && let Err(error) = crate::routes::bootstrap::client_bootstrap().await
            && error.status == dioxus::fullstack::StatusCode::UNAUTHORIZED
        {
            session_expired.set(true);
            return;
        }

        TimeoutFuture::new(backoff_ms).await;
        backoff_ms = (backoff_ms * 2).min(MAX_RECONNECT_DELAY_MS);
    }
}

pub fn launch(app: fn() -> Element) {
    dioxus::logger::initialize_default();

    LaunchBuilder::new().launch(app);
}
