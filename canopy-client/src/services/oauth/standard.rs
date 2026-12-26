use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::SystemTime,
};

use anyhow::{Context, anyhow};
use async_trait::async_trait;
use canopy_protocol::ApiScope;
use oauth2::{
    AccessToken as OAuthAccessToken, AsyncHttpClient, AuthType, AuthUrl, AuthorizationCode,
    ClientId, CsrfToken, EndpointNotSet, EndpointSet, HttpClientError, HttpRequest, HttpResponse,
    PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, RefreshToken, RevocationUrl, Scope,
    StandardRevocableToken, TokenResponse, TokenUrl,
    basic::{BasicClient, BasicTokenResponse, BasicTokenType},
};

use super::{AuthorizeOptions, OAuthAuthorizationRequest, OAuthBrowser, OAuthClient, OAuthError};
use crate::services::{
    auth::{AccessToken, ServerOrigin},
    credentials::Credentials,
};

#[derive(Clone)]
struct ReqwestOAuthHttp(reqwest::Client);

impl<'c> AsyncHttpClient<'c> for ReqwestOAuthHttp {
    type Error = HttpClientError<reqwest::Error>;

    type Future =
        Pin<Box<dyn Future<Output = Result<HttpResponse, Self::Error>> + Send + Sync + 'c>>;

    fn call(&'c self, request: HttpRequest) -> Self::Future {
        Box::pin(async move {
            let (parts, body) = request.into_parts();

            let mut req = self
                .0
                .request(parts.method, parts.uri.to_string())
                .body(body);

            for (name, value) in &parts.headers {
                req = req.header(name, value);
            }

            let response = req.send().await.map_err(Box::new)?;

            let mut builder = oauth2::http::Response::builder()
                .status(response.status())
                .version(response.version());

            for (name, value) in response.headers() {
                builder = builder.header(name, value);
            }

            let bytes = response.bytes().await.map_err(Box::new)?.to_vec();

            builder.body(bytes).map_err(HttpClientError::Http)
        })
    }
}

type CanopyOAuthClient =
    BasicClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointSet, EndpointSet>;

/// Standard RFC 6749 / 7009 / 7636 / 8707 [`OAuthClient`] built on `oauth2::basic::BasicClient`
/// with a reusable `reqwest::Client` and injected [`OAuthBrowser`].
#[derive(Clone)]
pub struct StandardOAuthClient {
    http: ReqwestOAuthHttp,
    client_id: ClientId,
    browser: Arc<dyn OAuthBrowser>,
}

impl StandardOAuthClient {
    /// Creates a [`StandardOAuthClient`] for `client_id` using `browser` for interactive sign-in.
    pub fn new(
        client_id: impl Into<String>,
        browser: Arc<dyn OAuthBrowser>,
    ) -> Result<Self, OAuthError> {
        let http = crate::http::build_http_client().context("build OAuth HTTP client")?;

        Ok(Self {
            http: ReqwestOAuthHttp(http),
            client_id: ClientId::new(client_id.into()),
            browser,
        })
    }

    fn client_for(&self, origin: &ServerOrigin) -> Result<CanopyOAuthClient, OAuthError> {
        let auth_url = AuthUrl::new(format!("{}/authorize", origin.as_str()))
            .context("invalid OAuth authorize URL")?;

        let token_url = TokenUrl::new(format!("{}/token", origin.as_str()))
            .context("invalid OAuth token URL")?;

        let revocation_url = RevocationUrl::new(format!("{}/revoke", origin.as_str()))
            .context("invalid OAuth revocation URL")?;

        Ok(BasicClient::new(self.client_id.clone())
            .set_auth_type(AuthType::RequestBody)
            .set_auth_uri(auth_url)
            .set_token_uri(token_url)
            .set_revocation_url(revocation_url))
    }

    fn credentials_from_token_response(
        response: BasicTokenResponse,
    ) -> Result<Credentials, OAuthError> {
        if *response.token_type() != BasicTokenType::Bearer {
            return Err(OAuthError::Protocol(anyhow!("invalid OAuth token type")));
        }

        let access_token: AccessToken = response
            .access_token()
            .secret()
            .parse()
            .context("invalid OAuth access token")?;

        let refresh_token = response
            .refresh_token()
            .map(|token| token.secret().to_owned())
            .filter(|token| !token.is_empty())
            .context("missing OAuth refresh token")?;

        let expires_in = response
            .expires_in()
            .context("missing OAuth token expiry")?;

        let expires_at = SystemTime::now()
            .checked_add(expires_in)
            .context("invalid OAuth token expiry")?;

        Ok(Credentials {
            access_token,
            refresh_token,
            expires_at,
        })
    }
}

struct PendingAuth {
    verifier: PkceCodeVerifier,
    expected_state: String,
    redirect_uri: RedirectUrl,
}

#[async_trait]
impl OAuthClient for StandardOAuthClient {
    async fn authorize(
        &self,
        origin: &ServerOrigin,
        options: AuthorizeOptions,
    ) -> Result<Credentials, OAuthError> {
        let base_client = self.client_for(origin)?;
        let resource = format!("{}/api", origin.as_str());
        let expected_issuer = origin.as_str().to_owned();
        let pending_slot: Arc<Mutex<Option<PendingAuth>>> = Arc::new(Mutex::new(None));

        let callback_url = {
            let pending_slot = Arc::clone(&pending_slot);
            let client = base_client.clone();
            let resource = resource.clone();
            let expected_issuer = expected_issuer.clone();

            self.browser
                .authorize(Box::new(move |redirect_uri| {
                    let redirect =
                        RedirectUrl::new(redirect_uri).context("invalid OAuth redirect URI")?;

                    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();

                    let scopes = if options.admin {
                        ApiScope::ALL.iter()
                    } else {
                        ApiScope::STANDARD.iter()
                    };

                    let redirect_client = client.clone().set_redirect_uri(redirect.clone());

                    let mut request = redirect_client
                        .authorize_url(|| CsrfToken::new_random_len(32))
                        .set_pkce_challenge(challenge)
                        .add_extra_param("resource", resource);

                    if let Some(tenant) = options
                        .tenant
                        .as_deref()
                        .map(str::trim)
                        .filter(|tenant| !tenant.is_empty())
                    {
                        request = request.add_extra_param("tenant", tenant);
                    }

                    for scope in scopes {
                        request = request.add_scope(Scope::new(scope.as_str().to_owned()));
                    }

                    let (url, state) = request.url();
                    let expected_state = state.secret().to_owned();

                    *pending_slot
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(PendingAuth {
                        verifier,
                        expected_state: expected_state.clone(),
                        redirect_uri: redirect,
                    });

                    Ok(OAuthAuthorizationRequest {
                        url,
                        expected_state,
                        expected_issuer,
                        options,
                    })
                }))
                .await?
        };

        let pending = pending_slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
            .context("OAuth browser did not build an authorization request")?;

        let mut code = None;
        let mut state = None;
        let mut iss = None;
        let mut error = None;

        for (key, value) in callback_url.query_pairs() {
            match key.as_ref() {
                "code" => {
                    if code.replace(value.into_owned()).is_some() {
                        return Err(OAuthError::Protocol(anyhow!(
                            "duplicate OAuth code parameter"
                        )));
                    }
                }
                "state" => {
                    if state.replace(value.into_owned()).is_some() {
                        return Err(OAuthError::Protocol(anyhow!(
                            "duplicate OAuth state parameter"
                        )));
                    }
                }
                "iss" => {
                    if iss.replace(value.into_owned()).is_some() {
                        return Err(OAuthError::Protocol(anyhow!(
                            "duplicate OAuth iss parameter"
                        )));
                    }
                }
                "error" => {
                    if error.replace(value.into_owned()).is_some() {
                        return Err(OAuthError::Protocol(anyhow!(
                            "duplicate OAuth error parameter"
                        )));
                    }
                }
                _ => {}
            }
        }

        if error.is_some() {
            return Err(OAuthError::Protocol(anyhow!("authorization declined")));
        }

        if state.as_deref() != Some(pending.expected_state.as_str()) {
            return Err(OAuthError::Protocol(anyhow!("OAuth state mismatch")));
        }

        if iss.as_deref() != Some(expected_issuer.as_str()) {
            return Err(OAuthError::Protocol(anyhow!("OAuth issuer mismatch")));
        }

        let code = code.context("missing authorization code")?;

        let response = base_client
            .set_redirect_uri(pending.redirect_uri)
            .exchange_code(AuthorizationCode::new(code))
            .set_pkce_verifier(pending.verifier)
            .add_extra_param("resource", resource)
            .request_async(&self.http)
            .await
            .context("exchange authorization code")?;

        Self::credentials_from_token_response(response)
    }

    async fn refresh(
        &self,
        origin: &ServerOrigin,
        refresh_token: &str,
    ) -> Result<Credentials, OAuthError> {
        let client = self.client_for(origin)?;
        let token = RefreshToken::new(refresh_token.to_owned());

        let response = client
            .exchange_refresh_token(&token)
            .request_async(&self.http)
            .await
            .context("refresh OAuth token")?;

        Self::credentials_from_token_response(response)
    }

    async fn revoke(
        &self,
        origin: &ServerOrigin,
        credentials: &Credentials,
    ) -> Result<(), OAuthError> {
        if origin.as_str().starts_with("http://") {
            let revoke_url = format!("{}/revoke", origin.as_str());

            for (token, hint) in [
                (credentials.refresh_token.as_str(), "refresh_token"),
                (credentials.access_token.as_str(), "access_token"),
            ] {
                let response = self
                    .http
                    .0
                    .post(&revoke_url)
                    .form(&[
                        ("token", token),
                        ("token_type_hint", hint),
                        ("client_id", self.client_id.as_str()),
                    ])
                    .send()
                    .await
                    .context("revoke OAuth credential")?;

                if !response.status().is_success() {
                    return Err(OAuthError::Protocol(anyhow!(
                        "OAuth revocation returned HTTP {}",
                        response.status()
                    )));
                }
            }

            return Ok(());
        }

        let client = self.client_for(origin)?;

        let tokens = [
            StandardRevocableToken::RefreshToken(RefreshToken::new(
                credentials.refresh_token.clone(),
            )),
            StandardRevocableToken::AccessToken(OAuthAccessToken::new(
                credentials.access_token.as_str().to_owned(),
            )),
        ];

        for token in tokens {
            client
                .revoke_token(token)
                .context("build OAuth revocation request")?
                .request_async(&self.http)
                .await
                .context("revoke OAuth credential")?;
        }

        Ok(())
    }
}
