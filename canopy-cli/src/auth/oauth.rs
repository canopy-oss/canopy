use std::time::{Duration, SystemTime};

use anyhow::{Context, ensure};
use async_trait::async_trait;
use axum::{Router, extract::Query, http::StatusCode, routing::get};
use canopy_protocol::{ApiScope, CLI_CLIENT_ID};
use oauth2::{CsrfToken, PkceCodeChallenge};
use tokio::{net::TcpListener, sync::mpsc};

use super::{AccessToken, Credentials, OAuthClient, OAuthError, ServerOrigin};

pub struct NativeOAuth;

#[derive(serde::Deserialize)]
struct Callback {
    state: String,
    iss: Option<String>,
    code: Option<String>,
    error: Option<String>,
}

#[derive(serde::Deserialize)]
struct Tokens {
    token_type: String,
    access_token: AccessToken,
    refresh_token: String,
    expires_in: u64,
}

fn http() -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?)
}

async fn exchange(origin: &ServerOrigin, params: &[(&str, &str)]) -> anyhow::Result<Credentials> {
    let response = http()?
        .post(format!("{}/token", origin.as_str()))
        .form(params)
        .send()
        .await?
        .error_for_status()?;

    let tokens = response.json::<Tokens>().await?;

    ensure!(
        tokens.token_type.eq_ignore_ascii_case("bearer") && !tokens.refresh_token.is_empty(),
        "invalid OAuth token response"
    );

    Ok(Credentials {
        access_token: tokens.access_token,
        refresh_token: tokens.refresh_token,
        expires_at: SystemTime::now()
            .checked_add(Duration::from_secs(tokens.expires_in))
            .context("invalid expiry")?,
    })
}

async fn login(
    origin: &ServerOrigin,
    no_browser: bool,
    admin: bool,
) -> anyhow::Result<Credentials> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let redirect = format!("http://{}/callback", listener.local_addr()?);
    let resource = format!("{}/api", origin.as_str());
    let state = CsrfToken::new_random_len(32);
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();

    let scopes = if admin {
        ApiScope::ALL.map(ApiScope::as_str).join(" ")
    } else {
        ApiScope::STANDARD.map(ApiScope::as_str).join(" ")
    };

    let url = url::Url::parse_with_params(
        &format!("{}/authorize", origin.as_str()),
        [
            ("response_type", "code"),
            ("client_id", CLI_CLIENT_ID),
            ("redirect_uri", &redirect),
            ("resource", &resource),
            ("scope", &scopes),
            ("state", state.secret()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
        ],
    )?;

    let (tx, mut rx) = mpsc::channel(1);
    let issuer = origin.as_str().to_owned();

    let app = Router::new().route(
        "/callback",
        get(move |Query(callback): Query<Callback>| {
            let valid = callback.state == *state.secret()
                && callback.iss.as_deref() == Some(issuer.as_str());
            let tx = tx.clone();

            async move {
                if !valid {
                    return (StatusCode::BAD_REQUEST, "Invalid login callback");
                }

                let approved = callback.error.is_none() && callback.code.is_some();

                if tx.try_send(callback).is_err() {
                    return (StatusCode::BAD_REQUEST, "Login already handled");
                }

                if approved {
                    (
                        StatusCode::OK,
                        "Authorization received. Return to your terminal.",
                    )
                } else {
                    (StatusCode::FORBIDDEN, "Authorization declined.")
                }
            }
        }),
    );

    if no_browser || open::that(url.as_str()).is_err() {
        eprintln!("Open this URL in your browser:\n{url}");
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

    let (result, callback) = tokio::join!(server.into_future(), receive);

    result?;

    let callback = callback.context("missing authorization")?;

    ensure!(callback.error.is_none(), "authorization declined");

    let code = callback.code.context("missing authorization code")?;

    exchange(
        origin,
        &[
            ("grant_type", "authorization_code"),
            ("client_id", CLI_CLIENT_ID),
            ("code", &code),
            ("redirect_uri", &redirect),
            ("code_verifier", verifier.secret()),
            ("resource", &resource),
        ],
    )
    .await
}

#[async_trait]
impl OAuthClient for NativeOAuth {
    async fn authorize(
        &self,
        origin: &ServerOrigin,
        no_browser: bool,
        admin: bool,
    ) -> Result<Credentials, OAuthError> {
        Ok(
            tokio::time::timeout(Duration::from_secs(600), login(origin, no_browser, admin))
                .await
                .context("login timed out")??,
        )
    }

    async fn refresh(&self, origin: &ServerOrigin, token: &str) -> Result<Credentials, OAuthError> {
        Ok(exchange(
            origin,
            &[
                ("grant_type", "refresh_token"),
                ("client_id", CLI_CLIENT_ID),
                ("refresh_token", token),
            ],
        )
        .await?)
    }

    async fn revoke(
        &self,
        origin: &ServerOrigin,
        credentials: &Credentials,
    ) -> Result<(), OAuthError> {
        let client = http()?;

        for (hint, token) in [
            ("refresh_token", credentials.refresh_token.as_str()),
            ("access_token", credentials.access_token.as_str()),
        ] {
            client
                .post(format!("{}/revoke", origin.as_str()))
                .form(&[
                    ("client_id", CLI_CLIENT_ID),
                    ("token", token),
                    ("token_type_hint", hint),
                ])
                .send()
                .await
                .context("send revocation")?
                .error_for_status()
                .context("revoke credential")?;
        }

        Ok(())
    }
}
