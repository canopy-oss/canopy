use std::{future::Future, sync::Arc};

use async_trait::async_trait;
use canopy_protocol::{PluginFilePath, PluginName};
use url::Url;

use super::{PluginFileClient, PluginFileError};
use crate::services::auth::{ServerOrigin, TenantBaseUrl, TokenProvider};

/// HTTP [`PluginFileClient`] backed by `reqwest`.
#[derive(Clone)]
pub struct HttpPluginFileClient {
    http: reqwest::Client,
    base_url: String,
    tokens: Option<Arc<dyn TokenProvider>>,
}

impl HttpPluginFileClient {
    /// Creates a bearer-authenticated [`HttpPluginFileClient`] for a server origin.
    pub fn new(
        http: reqwest::Client,
        server: ServerOrigin,
        tokens: Arc<dyn TokenProvider>,
    ) -> Self {
        Self {
            http,
            base_url: server.as_str().to_owned(),
            tokens: Some(tokens),
        }
    }

    /// Creates a cookie-authenticated [`HttpPluginFileClient`] scoped to a [`TenantBaseUrl`].
    pub fn for_tenant_cookies(http: reqwest::Client, tenant: &TenantBaseUrl) -> Self {
        Self {
            http,
            base_url: tenant.as_str().to_owned(),
            tokens: None,
        }
    }

    fn endpoint(&self, segments: &[&str]) -> Url {
        let mut url = Url::parse(&self.base_url).expect("validated base URL");

        {
            let mut path = url
                .path_segments_mut()
                .expect("HTTP(S) base URL supports path segments");

            path.pop_if_empty();

            for segment in segments {
                path.push(segment);
            }
        }

        url
    }

    async fn send_authenticated(&self, url: Url) -> Result<reqwest::Response, PluginFileError> {
        let http = &self.http;

        send_with_bearer_retry(
            self.tokens.as_deref(),
            |authorization| {
                let url = url.clone();

                async move {
                    let mut request = http.get(url);

                    if let Some(value) = authorization {
                        request = request.header(reqwest::header::AUTHORIZATION, value);
                    }

                    request
                        .send()
                        .await
                        .map_err(|err| PluginFileError::Network(err.into()))
                }
            },
            |response| response.status() == reqwest::StatusCode::UNAUTHORIZED,
        )
        .await
    }
}

async fn send_with_bearer_retry<R, F, Fut>(
    tokens: Option<&dyn TokenProvider>,
    mut send: F,
    is_unauthorized: impl Fn(&R) -> bool,
) -> Result<R, PluginFileError>
where
    F: FnMut(Option<String>) -> Fut,
    Fut: Future<Output = Result<R, PluginFileError>>,
{
    let Some(tokens) = tokens else {
        return send(None).await;
    };

    let token = tokens
        .access_token()
        .await
        .map_err(|err| PluginFileError::Unauthorized(err.into()))?;

    let response = send(Some(token.bearer_header_value())).await?;

    if !is_unauthorized(&response) {
        return Ok(response);
    }

    tokens.invalidate(&token);

    let refreshed = tokens
        .access_token()
        .await
        .map_err(|err| PluginFileError::Unauthorized(err.into()))?;

    send(Some(refreshed.bearer_header_value())).await
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl PluginFileClient for HttpPluginFileClient {
    async fn get_plugin_asset(
        &self,
        name: &PluginName,
        file_path: &PluginFilePath,
    ) -> Result<Option<Vec<u8>>, PluginFileError> {
        let path_str = file_path.as_path().to_string_lossy();

        let mut segments = vec!["plugins"];
        segments.extend(name.as_str().split('/'));
        segments.push("files");
        segments.extend(path_str.split('/'));

        let url = self.endpoint(&segments);
        let response = self.send_authenticated(url).await?;

        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }

        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            let message = response.text().await.unwrap_or_default();

            return Err(PluginFileError::Unauthorized(anyhow::anyhow!(
                "server returned error (401): {message}"
            )));
        }

        if !response.status().is_success() {
            let status = response.status().as_u16();
            let message = response.text().await.unwrap_or_default();

            return Err(PluginFileError::Server { status, message });
        }

        let bytes = response
            .bytes()
            .await
            .map_err(|err| PluginFileError::Network(err.into()))?
            .to_vec();

        Ok(Some(bytes))
    }

    fn plugin_asset_base_url(&self, name: &PluginName) -> String {
        let mut segments = vec!["plugins"];
        segments.extend(name.as_str().split('/'));
        segments.push("files");

        let url = self.endpoint(&segments);

        format!("{}/", url.as_str().trim_end_matches('/'))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::services::{
        auth::{AccessToken, MockTokenProvider, StaticTokenProvider, TokenError},
        oauth::OAuthError,
    };

    #[test]
    fn builds_name_only_asset_base_urls_for_scoped_and_unscoped_plugins() {
        let server: ServerOrigin = "https://canopy.example".parse().unwrap();
        let tokens: Arc<dyn TokenProvider> =
            Arc::new(StaticTokenProvider::new("test-token".parse().unwrap()));
        let bearer_client =
            HttpPluginFileClient::new(reqwest::Client::new(), server.clone(), tokens);
        let tenant = TenantBaseUrl::new(server, "acme").unwrap();
        let cookie_client =
            HttpPluginFileClient::for_tenant_cookies(reqwest::Client::new(), &tenant);

        let scoped: PluginName = "@canopy/plugin-workspace".parse().unwrap();
        let unscoped: PluginName = "hello-world".parse().unwrap();

        assert_eq!(
            bearer_client.plugin_asset_base_url(&scoped),
            "https://canopy.example/plugins/@canopy/plugin-workspace/files/",
        );

        assert_eq!(
            bearer_client.plugin_asset_base_url(&unscoped),
            "https://canopy.example/plugins/hello-world/files/",
        );

        assert_eq!(
            cookie_client.plugin_asset_base_url(&scoped),
            "https://canopy.example/t/acme/plugins/@canopy/plugin-workspace/files/",
        );
    }

    #[tokio::test]
    async fn bearer_retry_invalidates_refreshes_and_retries_once_on_unauthorized() {
        let tok_1: AccessToken = "tok-1".parse().unwrap();
        let tok_2: AccessToken = "tok-2".parse().unwrap();
        let tok_1_expected = tok_1.clone();
        let seen_headers = Arc::new(Mutex::new(Vec::new()));
        let seen_clone = Arc::clone(&seen_headers);

        let mut tokens = MockTokenProvider::new();
        let mut seq = mockall::Sequence::new();

        tokens
            .expect_access_token()
            .times(1)
            .in_sequence(&mut seq)
            .returning(move || Ok(tok_1.clone()));

        tokens
            .expect_invalidate()
            .times(1)
            .in_sequence(&mut seq)
            .withf(move |rejected| *rejected == tok_1_expected)
            .returning(|_| ());

        tokens
            .expect_access_token()
            .times(1)
            .in_sequence(&mut seq)
            .returning(move || Ok(tok_2.clone()));

        let status = send_with_bearer_retry(
            Some(&tokens),
            move |auth| {
                let seen = Arc::clone(&seen_clone);

                async move {
                    let mut guard = seen.lock().unwrap();
                    let attempt = guard.len();
                    guard.push(auth);

                    Ok(if attempt == 0 { 401u16 } else { 200u16 })
                }
            },
            |status| *status == 401,
        )
        .await
        .unwrap();

        assert_eq!(status, 200);
        assert_eq!(
            *seen_headers.lock().unwrap(),
            vec![
                Some("Bearer tok-1".to_owned()),
                Some("Bearer tok-2".to_owned()),
            ]
        );
    }

    #[tokio::test]
    async fn bearer_retry_surfaces_unauthorized_when_initial_or_refresh_token_fails() {
        let mut initial_fail = MockTokenProvider::new();

        initial_fail.expect_access_token().times(1).returning(|| {
            Err(TokenError::OAuth(OAuthError::Protocol(anyhow::anyhow!(
                "expired"
            ))))
        });

        let err = send_with_bearer_retry(
            Some(&initial_fail),
            |_| async {
                panic!("request should not be sent when initial token fetch fails");
                #[allow(unreachable_code)]
                Ok(200u16)
            },
            |status| *status == 401,
        )
        .await
        .unwrap_err();

        assert!(matches!(err, PluginFileError::Unauthorized(_)));

        let tok_1: AccessToken = "tok-1".parse().unwrap();
        let mut refresh_fail = MockTokenProvider::new();
        let mut seq = mockall::Sequence::new();

        refresh_fail
            .expect_access_token()
            .times(1)
            .in_sequence(&mut seq)
            .returning(move || Ok(tok_1.clone()));

        refresh_fail
            .expect_invalidate()
            .times(1)
            .in_sequence(&mut seq)
            .returning(|_| ());

        refresh_fail
            .expect_access_token()
            .times(1)
            .in_sequence(&mut seq)
            .returning(|| {
                Err(TokenError::OAuth(OAuthError::Protocol(anyhow::anyhow!(
                    "revoked"
                ))))
            });

        let attempts = Arc::new(Mutex::new(0usize));
        let attempts_clone = Arc::clone(&attempts);

        let err = send_with_bearer_retry(
            Some(&refresh_fail),
            move |_| {
                let attempts = Arc::clone(&attempts_clone);

                async move {
                    *attempts.lock().unwrap() += 1;

                    Ok(401u16)
                }
            },
            |status| *status == 401,
        )
        .await
        .unwrap_err();

        assert!(matches!(err, PluginFileError::Unauthorized(_)));
        assert_eq!(*attempts.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn cookie_mode_sends_without_authorization_header_and_does_not_retry() {
        let seen_headers = Arc::new(Mutex::new(Vec::new()));
        let seen_clone = Arc::clone(&seen_headers);

        let status = send_with_bearer_retry(
            None,
            move |auth| {
                let seen = Arc::clone(&seen_clone);

                async move {
                    seen.lock().unwrap().push(auth);

                    Ok(401u16)
                }
            },
            |status| *status == 401,
        )
        .await
        .unwrap();

        assert_eq!(status, 401);
        assert_eq!(*seen_headers.lock().unwrap(), vec![None]);
    }
}
