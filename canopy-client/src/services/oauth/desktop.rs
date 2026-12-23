use std::time::Duration;

use anyhow::Context;
use async_trait::async_trait;
use axum::{
    Router,
    extract::OriginalUri,
    http::{StatusCode, header},
    routing::get,
};
use tokio::{net::TcpListener, sync::mpsc};

use super::{OAuthAuthorizationRequest, OAuthBrowser, OAuthError};

const LOGIN_TIMEOUT: Duration = Duration::from_secs(600);

/// Desktop [`OAuthBrowser`] using the system browser and a one-shot local loopback callback server.
#[derive(Debug, Clone, Default)]
pub struct LoopbackOAuthBrowser;

#[async_trait]
impl OAuthBrowser for LoopbackOAuthBrowser {
    async fn authorize(
        &self,
        build_request: Box<
            dyn FnOnce(String) -> Result<OAuthAuthorizationRequest, OAuthError> + Send,
        >,
    ) -> Result<url::Url, OAuthError> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .context("bind loopback OAuth callback listener")?;

        let local_addr = listener.local_addr().context("read loopback address")?;
        let redirect_uri = format!("http://{local_addr}/callback");
        let request = build_request(redirect_uri)?;

        let (tx, mut rx) = mpsc::channel::<url::Url>(1);
        let expected_state = request.expected_state.clone();
        let expected_issuer = request.expected_issuer.clone();
        let callback_origin = format!("http://{local_addr}");

        let app = Router::new().route(
            "/callback",
            get(move |OriginalUri(uri): OriginalUri| {
                let expected_state = expected_state.clone();
                let expected_issuer = expected_issuer.clone();
                let callback_origin = callback_origin.clone();
                let tx = tx.clone();

                async move {
                    let headers = [
                        (header::CACHE_CONTROL, "no-store"),
                        (header::REFERRER_POLICY, "no-referrer"),
                    ];

                    let full_url = match url::Url::parse(&format!("{callback_origin}{uri}")) {
                        Ok(url) => url,
                        Err(_) => {
                            return (StatusCode::BAD_REQUEST, headers, "Invalid login callback");
                        }
                    };

                    let mut state = None;
                    let mut iss = None;
                    let mut code = None;
                    let mut error = None;
                    let mut duplicate = false;

                    for (key, value) in full_url.query_pairs() {
                        match key.as_ref() {
                            "state" => duplicate |= state.replace(value.into_owned()).is_some(),
                            "iss" => duplicate |= iss.replace(value.into_owned()).is_some(),
                            "code" => duplicate |= code.replace(value.into_owned()).is_some(),
                            "error" => duplicate |= error.replace(value.into_owned()).is_some(),
                            _ => {}
                        }
                    }

                    let valid = !duplicate
                        && state.as_deref() == Some(expected_state.as_str())
                        && iss.as_deref() == Some(expected_issuer.as_str());

                    if !valid {
                        return (StatusCode::BAD_REQUEST, headers, "Invalid login callback");
                    }

                    let approved = error.is_none() && code.is_some();

                    if tx.try_send(full_url).is_err() {
                        return (StatusCode::BAD_REQUEST, headers, "Login already handled");
                    }

                    if approved {
                        (
                            StatusCode::OK,
                            headers,
                            "Authorization received. Return to Canopy.",
                        )
                    } else {
                        (StatusCode::FORBIDDEN, headers, "Authorization declined.")
                    }
                }
            }),
        );

        if request.options.no_browser || open::that(request.url.as_str()).is_err() {
            eprintln!("Open this URL in your browser:\n{}", request.url);
        }

        let (stop, stopped) = tokio::sync::oneshot::channel();

        let server = axum::serve(listener, app).with_graceful_shutdown(async move {
            let _ = stopped.await;
        });

        let receive = async {
            let callback = rx.recv().await;
            let _ = stop.send(());

            callback
        };

        let (result, callback) = tokio::time::timeout(LOGIN_TIMEOUT, async {
            tokio::join!(server.into_future(), receive)
        })
        .await
        .context("login timed out")?;

        result.context("run loopback OAuth callback server")?;

        Ok(callback.context("missing authorization")?)
    }
}
