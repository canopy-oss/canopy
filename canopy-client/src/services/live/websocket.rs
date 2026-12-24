//! Binary WebSocket connector for `/api/live/{id}/ws`.

use std::{
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use async_trait::async_trait;
use canopy_protocol::{
    LiveObjectId,
    live::{LiveClientMessage, LiveServerMessage, decode_frame, encode_frame},
};
use futures::{Sink, Stream};
use url::Url;

use super::{BoxLiveStream, LiveConnector, LiveStreamError};
use crate::services::auth::{ServerOrigin, TenantBaseUrl, TokenProvider};

/// WebSocket [`LiveConnector`] targeting `/api/live/{id}/ws`.
#[derive(Clone)]
pub struct WebSocketLiveConnector {
    urls: LiveUrlBase,
    #[cfg(not(target_arch = "wasm32"))]
    tokens: Option<Arc<dyn TokenProvider>>,
}

#[derive(Clone)]
enum LiveUrlBase {
    Origin(ServerOrigin),
    Tenant(TenantBaseUrl),
}

impl LiveUrlBase {
    fn ws_url(&self, id: LiveObjectId) -> Url {
        match self {
            Self::Origin(origin) => origin.live_websocket_url(id),
            Self::Tenant(tenant) => tenant.live_websocket_url(id),
        }
    }
}

impl WebSocketLiveConnector {
    pub fn new(server: &ServerOrigin, tokens: Arc<dyn TokenProvider>) -> Self {
        #[cfg(target_arch = "wasm32")]
        let _ = tokens;

        Self {
            urls: LiveUrlBase::Origin(server.clone()),
            #[cfg(not(target_arch = "wasm32"))]
            tokens: Some(tokens),
        }
    }

    pub fn for_tenant_cookies(tenant: &TenantBaseUrl) -> Self {
        Self {
            urls: LiveUrlBase::Tenant(tenant.clone()),
            #[cfg(not(target_arch = "wasm32"))]
            tokens: None,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use tokio::net::TcpStream;
    use tokio_tungstenite::{
        MaybeTlsStream, WebSocketStream,
        tungstenite::{
            Message,
            client::IntoClientRequest,
            http::header::{AUTHORIZATION, HeaderValue},
        },
    };

    use super::*;

    struct WsLiveStream {
        socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    }

    impl Stream for WsLiveStream {
        type Item = Result<LiveServerMessage, LiveStreamError>;

        fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            loop {
                match Pin::new(&mut self.socket).poll_next(cx) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(None) => return Poll::Ready(None),
                    Poll::Ready(Some(Err(err))) => {
                        return Poll::Ready(Some(Err(LiveStreamError::Transport(err.into()))));
                    }
                    Poll::Ready(Some(Ok(Message::Binary(bytes)))) => {
                        let parsed = decode_frame::<LiveServerMessage>(&bytes)
                            .map_err(|err| LiveStreamError::Transport(err.into()));

                        return Poll::Ready(Some(parsed));
                    }
                    Poll::Ready(Some(Ok(Message::Close(_)))) => return Poll::Ready(None),
                    Poll::Ready(Some(Ok(
                        Message::Text(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_),
                    ))) => continue,
                }
            }
        }
    }

    impl Sink<LiveClientMessage> for WsLiveStream {
        type Error = LiveStreamError;

        fn poll_ready(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Pin::new(&mut self.socket)
                .poll_ready(cx)
                .map_err(|err| LiveStreamError::Transport(err.into()))
        }

        fn start_send(
            mut self: Pin<&mut Self>,
            item: LiveClientMessage,
        ) -> Result<(), Self::Error> {
            let bytes =
                encode_frame(&item).map_err(|err| LiveStreamError::Transport(err.into()))?;

            Pin::new(&mut self.socket)
                .start_send(Message::Binary(bytes.into()))
                .map_err(|err| LiveStreamError::Transport(err.into()))
        }

        fn poll_flush(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Pin::new(&mut self.socket)
                .poll_flush(cx)
                .map_err(|err| LiveStreamError::Transport(err.into()))
        }

        fn poll_close(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Pin::new(&mut self.socket)
                .poll_close(cx)
                .map_err(|err| LiveStreamError::Transport(err.into()))
        }
    }

    #[async_trait]
    impl LiveConnector for WebSocketLiveConnector {
        async fn connect(&self, object_id: LiveObjectId) -> Result<BoxLiveStream, LiveStreamError> {
            let ws_url = self.urls.ws_url(object_id);

            let mut request = ws_url
                .as_str()
                .into_client_request()
                .map_err(|err| LiveStreamError::Transport(err.into()))?;

            if let Some(tokens) = &self.tokens {
                let token = tokens
                    .access_token()
                    .await
                    .map_err(|err| LiveStreamError::Transport(err.into()))?;

                let mut auth = HeaderValue::from_str(&token.bearer_header_value())
                    .map_err(|err| LiveStreamError::Transport(err.into()))?;

                auth.set_sensitive(true);
                request.headers_mut().insert(AUTHORIZATION, auth);
            }

            let (socket, _) = tokio_tungstenite::connect_async(request)
                .await
                .map_err(|err| LiveStreamError::Transport(err.into()))?;

            Ok(Box::pin(WsLiveStream { socket }))
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use gloo_net::websocket::{Message, futures::WebSocket};

    use super::*;

    struct BrowserWsLiveStream {
        socket: WebSocket,
    }

    impl Stream for BrowserWsLiveStream {
        type Item = Result<LiveServerMessage, LiveStreamError>;

        fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            loop {
                match Pin::new(&mut self.socket).poll_next(cx) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(None) => return Poll::Ready(None),
                    Poll::Ready(Some(Err(err))) => {
                        return Poll::Ready(Some(Err(LiveStreamError::Transport(
                            anyhow::anyhow!("{err}"),
                        ))));
                    }
                    Poll::Ready(Some(Ok(Message::Bytes(bytes)))) => {
                        let parsed = decode_frame::<LiveServerMessage>(&bytes)
                            .map_err(|err| LiveStreamError::Transport(err.into()));

                        return Poll::Ready(Some(parsed));
                    }
                    Poll::Ready(Some(Ok(Message::Text(_)))) => continue,
                }
            }
        }
    }

    impl Sink<LiveClientMessage> for BrowserWsLiveStream {
        type Error = LiveStreamError;

        fn poll_ready(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Pin::new(&mut self.socket)
                .poll_ready(cx)
                .map_err(|err| LiveStreamError::Transport(anyhow::anyhow!("{err}")))
        }

        fn start_send(
            mut self: Pin<&mut Self>,
            item: LiveClientMessage,
        ) -> Result<(), Self::Error> {
            let bytes =
                encode_frame(&item).map_err(|err| LiveStreamError::Transport(err.into()))?;

            Pin::new(&mut self.socket)
                .start_send(Message::Bytes(bytes))
                .map_err(|err| LiveStreamError::Transport(anyhow::anyhow!("{err}")))
        }

        fn poll_flush(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Pin::new(&mut self.socket)
                .poll_flush(cx)
                .map_err(|err| LiveStreamError::Transport(anyhow::anyhow!("{err}")))
        }

        fn poll_close(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Pin::new(&mut self.socket)
                .poll_close(cx)
                .map_err(|err| LiveStreamError::Transport(anyhow::anyhow!("{err}")))
        }
    }

    #[async_trait(?Send)]
    impl LiveConnector for WebSocketLiveConnector {
        async fn connect(&self, object_id: LiveObjectId) -> Result<BoxLiveStream, LiveStreamError> {
            let ws_url = self.urls.ws_url(object_id);

            let socket = WebSocket::open(ws_url.as_str())
                .map_err(|err| LiveStreamError::Transport(anyhow::anyhow!("{err}")))?;

            Ok(Box::pin(BrowserWsLiveStream { socket }))
        }
    }
}
