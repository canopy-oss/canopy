use std::{
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use async_trait::async_trait;
use canopy_protocol::events::{ClientMessage, ServerMessage};
use futures::{Sink, Stream};
use url::Url;

use super::{BoxEventStream, EventConnector, EventStreamError};
use crate::services::auth::{ServerOrigin, TenantBaseUrl, TokenProvider};

/// WebSocket [`EventConnector`] connecting to `/api/events` (or `/t/{tenant}/api/events` when tenant-scoped).
#[derive(Clone)]
pub struct WebSocketEventConnector {
    url: Url,
    #[cfg(not(target_arch = "wasm32"))]
    tokens: Option<Arc<dyn TokenProvider>>,
}

impl WebSocketEventConnector {
    pub fn new(server: &ServerOrigin, tokens: Arc<dyn TokenProvider>) -> Self {
        #[cfg(target_arch = "wasm32")]
        let _ = tokens;

        Self {
            url: server.events_websocket_url(),
            #[cfg(not(target_arch = "wasm32"))]
            tokens: Some(tokens),
        }
    }

    pub fn for_tenant_cookies(tenant: &TenantBaseUrl) -> Self {
        Self {
            url: tenant.events_websocket_url(),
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

    struct WsEventStream {
        socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    }

    impl Stream for WsEventStream {
        type Item = Result<ServerMessage, EventStreamError>;

        fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            loop {
                match Pin::new(&mut self.socket).poll_next(cx) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(None) => return Poll::Ready(None),
                    Poll::Ready(Some(Err(err))) => {
                        return Poll::Ready(Some(Err(EventStreamError::Transport(err.into()))));
                    }
                    Poll::Ready(Some(Ok(Message::Text(text)))) => {
                        let parsed = serde_json::from_str::<ServerMessage>(text.as_str())
                            .map_err(|err| EventStreamError::Transport(err.into()));

                        return Poll::Ready(Some(parsed));
                    }
                    Poll::Ready(Some(Ok(Message::Binary(bytes)))) => {
                        let parsed = serde_json::from_slice::<ServerMessage>(&bytes)
                            .map_err(|err| EventStreamError::Transport(err.into()));

                        return Poll::Ready(Some(parsed));
                    }
                    Poll::Ready(Some(Ok(Message::Close(_)))) => return Poll::Ready(None),
                    Poll::Ready(Some(Ok(
                        Message::Ping(_) | Message::Pong(_) | Message::Frame(_),
                    ))) => continue,
                }
            }
        }
    }

    impl Sink<ClientMessage> for WsEventStream {
        type Error = EventStreamError;

        fn poll_ready(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Pin::new(&mut self.socket)
                .poll_ready(cx)
                .map_err(|err| EventStreamError::Transport(err.into()))
        }

        fn start_send(mut self: Pin<&mut Self>, item: ClientMessage) -> Result<(), Self::Error> {
            let json = serde_json::to_string(&item)
                .map_err(|err| EventStreamError::Transport(err.into()))?;

            Pin::new(&mut self.socket)
                .start_send(Message::Text(json.into()))
                .map_err(|err| EventStreamError::Transport(err.into()))
        }

        fn poll_flush(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Pin::new(&mut self.socket)
                .poll_flush(cx)
                .map_err(|err| EventStreamError::Transport(err.into()))
        }

        fn poll_close(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Pin::new(&mut self.socket)
                .poll_close(cx)
                .map_err(|err| EventStreamError::Transport(err.into()))
        }
    }

    #[async_trait]
    impl EventConnector for WebSocketEventConnector {
        async fn connect(&self) -> Result<BoxEventStream, EventStreamError> {
            let mut request = self
                .url
                .as_str()
                .into_client_request()
                .map_err(|err| EventStreamError::Transport(err.into()))?;

            if let Some(tokens) = &self.tokens {
                let token = tokens
                    .access_token()
                    .await
                    .map_err(|err| EventStreamError::Transport(err.into()))?;

                let mut auth = HeaderValue::from_str(&token.bearer_header_value())
                    .map_err(|err| EventStreamError::Transport(err.into()))?;

                auth.set_sensitive(true);
                request.headers_mut().insert(AUTHORIZATION, auth);
            }

            let (socket, _) = tokio_tungstenite::connect_async(request)
                .await
                .map_err(|err| EventStreamError::Transport(err.into()))?;

            Ok(Box::pin(WsEventStream { socket }))
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use gloo_net::websocket::{Message, futures::WebSocket};

    use super::*;

    struct BrowserWsEventStream {
        socket: WebSocket,
    }

    impl Stream for BrowserWsEventStream {
        type Item = Result<ServerMessage, EventStreamError>;

        fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            match Pin::new(&mut self.socket).poll_next(cx) {
                Poll::Pending => Poll::Pending,
                Poll::Ready(None) => Poll::Ready(None),
                Poll::Ready(Some(Err(err))) => Poll::Ready(Some(Err(EventStreamError::Transport(
                    anyhow::anyhow!("{err}"),
                )))),
                Poll::Ready(Some(Ok(Message::Text(text)))) => {
                    let parsed = serde_json::from_str::<ServerMessage>(&text)
                        .map_err(|err| EventStreamError::Transport(err.into()));

                    Poll::Ready(Some(parsed))
                }
                Poll::Ready(Some(Ok(Message::Bytes(bytes)))) => {
                    let parsed = serde_json::from_slice::<ServerMessage>(&bytes)
                        .map_err(|err| EventStreamError::Transport(err.into()));

                    Poll::Ready(Some(parsed))
                }
            }
        }
    }

    impl Sink<ClientMessage> for BrowserWsEventStream {
        type Error = EventStreamError;

        fn poll_ready(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Pin::new(&mut self.socket)
                .poll_ready(cx)
                .map_err(|err| EventStreamError::Transport(anyhow::anyhow!("{err}")))
        }

        fn start_send(mut self: Pin<&mut Self>, item: ClientMessage) -> Result<(), Self::Error> {
            let json = serde_json::to_string(&item)
                .map_err(|err| EventStreamError::Transport(err.into()))?;

            Pin::new(&mut self.socket)
                .start_send(Message::Text(json))
                .map_err(|err| EventStreamError::Transport(anyhow::anyhow!("{err}")))
        }

        fn poll_flush(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Pin::new(&mut self.socket)
                .poll_flush(cx)
                .map_err(|err| EventStreamError::Transport(anyhow::anyhow!("{err}")))
        }

        fn poll_close(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Pin::new(&mut self.socket)
                .poll_close(cx)
                .map_err(|err| EventStreamError::Transport(anyhow::anyhow!("{err}")))
        }
    }

    #[async_trait(?Send)]
    impl EventConnector for WebSocketEventConnector {
        async fn connect(&self) -> Result<BoxEventStream, EventStreamError> {
            let socket = WebSocket::open(self.url.as_str())
                .map_err(|err| EventStreamError::Transport(anyhow::anyhow!("{err}")))?;

            Ok(Box::pin(BrowserWsEventStream { socket }))
        }
    }
}
