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
    use crate::services::{
        auth::{AccessToken, TokenError},
        credentials::CredentialStoreError,
    };

    fn map_token_error(err: TokenError) -> LiveStreamError {
        match err {
            TokenError::Credentials(CredentialStoreError::Missing) => LiveStreamError::Unauthorized,
            other => LiveStreamError::Transport(other.into()),
        }
    }

    fn build_request(
        ws_url: &Url,
        token: Option<&AccessToken>,
    ) -> Result<tokio_tungstenite::tungstenite::http::Request<()>, LiveStreamError> {
        let mut request = ws_url
            .as_str()
            .into_client_request()
            .map_err(|err| LiveStreamError::Transport(err.into()))?;

        if let Some(token) = token {
            let mut auth = HeaderValue::from_str(&token.bearer_header_value())
                .map_err(|err| LiveStreamError::Transport(err.into()))?;

            auth.set_sensitive(true);
            request.headers_mut().insert(AUTHORIZATION, auth);
        }

        Ok(request)
    }

    fn map_connect_error(err: tokio_tungstenite::tungstenite::Error) -> LiveStreamError {
        match err {
            tokio_tungstenite::tungstenite::Error::Http(resp)
                if resp.status() == reqwest::StatusCode::UNAUTHORIZED =>
            {
                LiveStreamError::Unauthorized
            }
            other => LiveStreamError::Transport(other.into()),
        }
    }

    async fn connect_with_bearer_retry<S, F, Fut>(
        tokens: Option<&dyn TokenProvider>,
        mut connect: F,
    ) -> Result<S, LiveStreamError>
    where
        F: FnMut(Option<AccessToken>) -> Fut,
        Fut: Future<Output = Result<S, LiveStreamError>>,
    {
        let Some(tokens) = tokens else {
            return connect(None).await;
        };

        let token = tokens.access_token().await.map_err(map_token_error)?;

        match connect(Some(token.clone())).await {
            Ok(stream) => Ok(stream),
            Err(LiveStreamError::Unauthorized) => {
                tokens.invalidate(&token);

                let refreshed = tokens.access_token().await.map_err(map_token_error)?;

                connect(Some(refreshed)).await
            }
            Err(err) => Err(err),
        }
    }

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

            let socket = connect_with_bearer_retry(self.tokens.as_deref(), |token| {
                let ws_url = ws_url.clone();

                async move {
                    let request = build_request(&ws_url, token.as_ref())?;

                    let (socket, _) = tokio_tungstenite::connect_async(request)
                        .await
                        .map_err(map_connect_error)?;

                    Ok(socket)
                }
            })
            .await?;

            Ok(Box::pin(WsLiveStream { socket }))
        }
    }

    #[cfg(test)]
    mod tests {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        use super::*;
        use crate::services::{auth::MockTokenProvider, credentials::CredentialStoreError};

        #[tokio::test]
        async fn bearer_retry_invalidates_refreshes_and_retries_once_on_unauthorized() {
            let first: AccessToken = "stale-token".parse().unwrap();
            let second: AccessToken = "fresh-token".parse().unwrap();
            let token_calls = Arc::new(AtomicUsize::new(0));
            let connect_calls = Arc::new(AtomicUsize::new(0));
            let mut tokens = MockTokenProvider::new();

            tokens.expect_access_token().times(2).returning({
                let first = first.clone();
                let second = second.clone();
                let token_calls = Arc::clone(&token_calls);

                move || {
                    if token_calls.fetch_add(1, Ordering::SeqCst) == 0 {
                        Ok(first.clone())
                    } else {
                        Ok(second.clone())
                    }
                }
            });

            tokens
                .expect_invalidate()
                .times(1)
                .withf({
                    let first = first.clone();
                    move |rejected| rejected == &first
                })
                .return_const(());

            let result = connect_with_bearer_retry(Some(&tokens), |token| {
                let connect_calls = Arc::clone(&connect_calls);
                let first = first.clone();
                let second = second.clone();

                async move {
                    if connect_calls.fetch_add(1, Ordering::SeqCst) == 0 {
                        assert_eq!(token, Some(first));
                        Err(LiveStreamError::Unauthorized)
                    } else {
                        assert_eq!(token, Some(second));
                        Ok("connected")
                    }
                }
            })
            .await;

            assert_eq!(result.unwrap(), "connected");
        }

        #[tokio::test]
        async fn bearer_retry_returns_unauthorized_when_retry_still_fails() {
            let first: AccessToken = "stale-token".parse().unwrap();
            let second: AccessToken = "still-bad-token".parse().unwrap();
            let token_calls = Arc::new(AtomicUsize::new(0));
            let mut tokens = MockTokenProvider::new();

            tokens.expect_access_token().times(2).returning({
                let first = first.clone();
                let second = second.clone();
                let token_calls = Arc::clone(&token_calls);

                move || {
                    if token_calls.fetch_add(1, Ordering::SeqCst) == 0 {
                        Ok(first.clone())
                    } else {
                        Ok(second.clone())
                    }
                }
            });

            tokens.expect_invalidate().times(1).return_const(());

            let err = connect_with_bearer_retry(Some(&tokens), |_| async {
                Err::<(), _>(LiveStreamError::Unauthorized)
            })
            .await
            .unwrap_err();

            assert!(matches!(err, LiveStreamError::Unauthorized));
        }

        #[tokio::test]
        async fn bearer_retry_maps_missing_credentials_to_unauthorized() {
            let mut tokens = MockTokenProvider::new();

            tokens
                .expect_access_token()
                .times(1)
                .returning(|| Err(TokenError::Credentials(CredentialStoreError::Missing)));

            let err = connect_with_bearer_retry(Some(&tokens), |_| async { Ok(()) })
                .await
                .unwrap_err();

            assert!(matches!(err, LiveStreamError::Unauthorized));
        }

        #[tokio::test]
        async fn cookie_mode_connects_without_bearer_and_propagates_unauthorized() {
            let err = connect_with_bearer_retry(None, |token| async move {
                assert!(token.is_none());
                Err::<(), _>(LiveStreamError::Unauthorized)
            })
            .await
            .unwrap_err();

            assert!(matches!(err, LiveStreamError::Unauthorized));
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
