use std::time::Duration;

use anyhow::anyhow;
use backon::{ExponentialBuilder, Retryable};
use canopy_api_client::{Client, Error};
use canopy_host_bridge::{EventBusError, OutboundConnection, PluginHostBridge};
use canopy_protocol::events::{ClientMessage, EventStreamError, ServerMessage};
use futures_util::{SinkExt, StreamExt, future};
use gloo_net::websocket::{Message, WebSocketError, futures::WebSocket};
use web_sys::{Window, js_sys};

/// Initial delay before reconnecting the event WebSocket.
const INITIAL_RECONNECT_DELAY: Duration = Duration::from_secs(1);

/// Maximum delay between event WebSocket reconnect attempts.
const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(30);

/// Error returned when deriving an event WebSocket URL from a browser [`Window`].
#[derive(Debug, thiserror::Error)]
#[error("failed to derive event websocket url: {0}")]
pub struct WebsocketUrlError(#[from] anyhow::Error);

/// WebSocket URL targeting the host `/api/events` endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebsocketUrl(String);

impl WebsocketUrl {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<&Window> for WebsocketUrl {
    type Error = WebsocketUrlError;

    fn try_from(window: &Window) -> Result<Self, Self::Error> {
        let location = window.location();

        let protocol = location
            .protocol()
            .map_err(|error| WebsocketUrlError(anyhow!("missing window protocol: {error:?}")))?;

        let host = location
            .host()
            .map_err(|error| WebsocketUrlError(anyhow!("missing window host: {error:?}")))?;

        let scheme = match protocol.as_str() {
            "https:" => "wss",
            _ => "ws",
        };

        Ok(Self(format!("{scheme}://{host}/api/events")))
    }
}

impl TryFrom<Window> for WebsocketUrl {
    type Error = WebsocketUrlError;

    fn try_from(window: Window) -> Result<Self, Self::Error> {
        Self::try_from(&window)
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum EventStreamLoopError {
    #[error("invalid websocket configuration")]
    InvalidWebsocketConfiguration,
    #[error("failed to verify session before opening event stream: {0}")]
    BootstrapFailed(#[from] Error<canopy_api_client::types::ErrorResponse>),
    #[error("event bus produced an error: {0}")]
    EventBusError(#[from] EventBusError),
}

impl EventStreamLoopError {
    fn retryable(&self) -> bool {
        match self {
            Self::InvalidWebsocketConfiguration => false,
            Self::BootstrapFailed(error) => !matches!(
                error,
                Error::ErrorResponse(response)
                    if response.status() == 401 || response.status() == 409
            ),
            Self::EventBusError(EventBusError::AlreadyConnected) => false,
            Self::EventBusError(EventBusError::Stream(_)) => true,
        }
    }
}

fn decode_message(
    item: Result<Message, WebSocketError>,
) -> Result<ServerMessage, EventStreamError> {
    match item {
        Ok(Message::Text(text)) => {
            serde_json::from_str(&text).map_err(|error| EventStreamError::Transport(error.into()))
        }
        Ok(Message::Bytes(bytes)) => serde_json::from_slice(&bytes)
            .map_err(|error| EventStreamError::Transport(error.into())),
        Err(error) => Err(EventStreamError::Transport(error.into())),
    }
}

fn encode_message(message: ClientMessage) -> Result<Message, EventStreamError> {
    serde_json::to_string(&message)
        .map(Message::Text)
        .map_err(|error| EventStreamError::Transport(error.into()))
}

/// Maintains the authenticated event WebSocket connection and bridges it into [`PluginHostBridge`].
pub struct WebsocketEventStream {
    url: WebsocketUrl,
    client: Client,
}

impl WebsocketEventStream {
    pub fn new(url: WebsocketUrl, client: Client) -> Self {
        Self { url, client }
    }

    /// Runs the reconnect loop until a fatal or unauthorized error occurs.
    pub async fn run<O>(&self, handler: &PluginHostBridge<O>) -> EventStreamLoopError
    where
        O: OutboundConnection,
    {
        loop {
            let result = (|| async {
                self.client.client_bootstrap().await?;

                let Ok(socket) = WebSocket::open(self.url.as_str()) else {
                    return Err(EventStreamLoopError::InvalidWebsocketConfiguration);
                };

                let socket = socket
                    .map(decode_message)
                    .sink_map_err(|error| EventStreamError::Transport(error.into()))
                    .with(|message| future::ready(encode_message(message)));

                handler
                    .broadcast_event_stream(socket)
                    .await
                    .map_err(Into::into)
            })
            .retry(
                ExponentialBuilder::default()
                    .with_min_delay(INITIAL_RECONNECT_DELAY)
                    .with_max_delay(MAX_RECONNECT_DELAY)
                    .with_jitter()
                    .with_jitter_seed((js_sys::Math::random() * (u64::MAX as f64)) as u64)
                    .without_max_times(),
            )
            .when(EventStreamLoopError::retryable)
            .await;

            match result {
                Ok(()) => tracing::info!("event websocket disconnected, reconnecting ..."),
                Err(error) => {
                    tracing::error!(?error, "unexpected end to event stream loop, terminating");

                    return error;
                }
            }
        }
    }
}
