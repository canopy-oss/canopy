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
    use std::future::Future;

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
    use crate::services::auth::AccessToken;

    enum HandshakeError {
        Unauthorized(anyhow::Error),
        Transport(anyhow::Error),
    }

    async fn connect_with_bearer_invalidation<S, F, Fut>(
        tokens: Option<&dyn TokenProvider>,
        mut connect: F,
    ) -> Result<S, EventStreamError>
    where
        F: FnMut(Option<AccessToken>) -> Fut,
        Fut: Future<Output = Result<S, HandshakeError>>,
    {
        let used_token = match tokens {
            Some(tokens) => Some(
                tokens
                    .access_token()
                    .await
                    .map_err(|err| EventStreamError::Transport(err.into()))?,
            ),
            None => None,
        };

        connect(used_token.clone()).await.map_err(|err| match err {
            HandshakeError::Unauthorized(err) => {
                if let (Some(tokens), Some(token)) = (tokens, &used_token) {
                    tokens.invalidate(token);
                }

                EventStreamError::Transport(err)
            }
            HandshakeError::Transport(err) => EventStreamError::Transport(err),
        })
    }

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
            let url = self.url.clone();

            let socket = connect_with_bearer_invalidation(self.tokens.as_deref(), |token| {
                let url = url.clone();

                async move {
                    let mut request = url
                        .as_str()
                        .into_client_request()
                        .map_err(|err| HandshakeError::Transport(err.into()))?;

                    if let Some(token) = token {
                        let mut auth = HeaderValue::from_str(&token.bearer_header_value())
                            .map_err(|err| HandshakeError::Transport(err.into()))?;

                        auth.set_sensitive(true);
                        request.headers_mut().insert(AUTHORIZATION, auth);
                    }

                    let (socket, _) = tokio_tungstenite::connect_async(request).await.map_err(
                        |err| match err {
                            tokio_tungstenite::tungstenite::Error::Http(resp)
                                if resp.status() == reqwest::StatusCode::UNAUTHORIZED =>
                            {
                                HandshakeError::Unauthorized(
                                    tokio_tungstenite::tungstenite::Error::Http(resp).into(),
                                )
                            }
                            other => HandshakeError::Transport(other.into()),
                        },
                    )?;

                    Ok(socket)
                }
            })
            .await?;

            Ok(Box::pin(WsEventStream { socket }))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::services::auth::MockTokenProvider;

        #[tokio::test]
        async fn invalidates_token_when_handshake_returns_unauthorized() {
            let stale: AccessToken = "stale-event-token".parse().unwrap();
            let mut tokens = MockTokenProvider::new();

            tokens.expect_access_token().times(1).returning({
                let stale = stale.clone();
                move || Ok(stale.clone())
            });

            tokens
                .expect_invalidate()
                .times(1)
                .withf({
                    let stale = stale.clone();
                    move |rejected| rejected == &stale
                })
                .return_const(());

            let result = connect_with_bearer_invalidation(Some(&tokens), |token| {
                let stale = stale.clone();

                async move {
                    assert_eq!(token, Some(stale));
                    Err::<(), _>(HandshakeError::Unauthorized(anyhow::anyhow!("401")))
                }
            })
            .await;

            assert!(result.is_err());
        }

        #[tokio::test]
        async fn does_not_invalidate_token_on_non_auth_transport_error() {
            let token: AccessToken = "valid-event-token".parse().unwrap();
            let mut tokens = MockTokenProvider::new();

            tokens.expect_access_token().times(1).returning({
                let token = token.clone();
                move || Ok(token.clone())
            });

            tokens.expect_invalidate().times(0);

            let result = connect_with_bearer_invalidation(Some(&tokens), |_| async {
                Err::<(), _>(HandshakeError::Transport(anyhow::anyhow!(
                    "connection reset"
                )))
            })
            .await;

            assert!(result.is_err());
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
