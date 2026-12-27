use std::time::Duration;

use aws_lc_rs::digest::{SHA256, digest};
use canopy_server_repositories::{
    pending_login::PendingLogin,
    tenant::{AuthConfig, TenantOidcConfig, TenantSlug},
};
use chrono::{DateTime, Utc};
use openidconnect::{
    AsyncHttpClient, AuthType, ClientId, ClientSecret, CsrfToken, HttpRequest, IssuerUrl, Nonce,
    PkceCodeChallenge, RedirectUrl, Scope,
    core::{
        CoreAuthenticationFlow, CoreClient, CoreClientAuthMethod, CoreGrantType, CoreResponseType,
    },
    reqwest,
    url::Url,
};

use super::{
    AuthenticationService, AuthenticationServiceError,
    discovery::{self, OidcProviderMetadata},
};

#[cfg(test)]
mod tests;

/// Instructions for the HTTP login route. Never serialize this as a public API response.
pub struct TenantLogin {
    pub authorization_url: Url,
    /// Use this transaction's state as the cookie-name suffix.
    pub state: CsrfToken,
    /// Set only in a host-only, HttpOnly, Secure, SameSite=Lax cookie.
    /// Use a per-state cookie name to support concurrent logins, and delete it on callback.
    pub browser_binding: CsrfToken,
    pub expires_at: DateTime<Utc>,
}

impl AuthenticationService {
    /// Start a tenant-scoped Authorization Code + S256 PKCE transaction.
    /// Resolves the UI-facing slug to an internal tenant ID. The route sets
    /// the browser-binding cookie, and returns the URL or a redirect with Cache-Control: no-store.
    /// Tenant OIDC settings must be managed by trusted administrators, since discovery
    /// contacts their configured issuer and its advertised JWKS endpoint.
    #[tracing::instrument(skip_all, fields(tenant = %tenant_slug))]
    pub async fn login_tenant(
        &self,
        tenant_slug: &str,
    ) -> Result<TenantLogin, AuthenticationServiceError> {
        self.login_tenant_with_return_path(tenant_slug, None).await
    }

    #[tracing::instrument(skip_all, fields(tenant = %tenant_slug))]
    pub async fn login_tenant_with_return_path(
        &self,
        tenant_slug: &str,
        return_path: Option<&str>,
    ) -> Result<TenantLogin, AuthenticationServiceError> {
        let http_client = http_client(self.config.allow_insecure_loopback)?;

        self.login_tenant_inner(tenant_slug, return_path, None, &http_client)
            .await
    }

    /// Starts an upstream OIDC login bound to a pending OAuth authorization transaction.
    #[tracing::instrument(skip_all, fields(tenant = %tenant_slug, %oauth_transaction_id))]
    pub async fn login_tenant_for_oauth(
        &self,
        tenant_slug: &str,
        oauth_transaction_id: uuid::Uuid,
    ) -> Result<TenantLogin, AuthenticationServiceError> {
        let http_client = http_client(self.config.allow_insecure_loopback)?;
        let return_path = format!("/oauth/consent?txn={oauth_transaction_id}");

        self.login_tenant_inner(
            tenant_slug,
            Some(&return_path),
            Some(oauth_transaction_id),
            &http_client,
        )
        .await
    }

    #[cfg(test)]
    async fn login_tenant_with_http_client<C>(
        &self,
        tenant_slug: &str,
        http_client: &C,
    ) -> Result<TenantLogin, AuthenticationServiceError>
    where
        C: for<'c> AsyncHttpClient<'c, Future: Send> + Sync,
    {
        self.login_tenant_inner(tenant_slug, None, None, http_client)
            .await
    }

    async fn login_tenant_inner<C>(
        &self,
        tenant_slug: &str,
        return_path: Option<&str>,
        oauth_transaction_id: Option<uuid::Uuid>,
        http_client: &C,
    ) -> Result<TenantLogin, AuthenticationServiceError>
    where
        C: for<'c> AsyncHttpClient<'c, Future: Send> + Sync,
    {
        let tenant_slug = TenantSlug::try_from(tenant_slug.to_owned())
            .map_err(|_| AuthenticationServiceError::InvalidTenantSlug)?;

        let tenant = self
            .tenant_repository
            .get_by_slug(&tenant_slug)
            .await?
            .ok_or(AuthenticationServiceError::TenantNotFound)?;
        let tenant_id = tenant.id;

        let config = match tenant.auth {
            AuthConfig::Disabled => return Err(AuthenticationServiceError::TenantDisabled),
            AuthConfig::Passkey => {
                return Ok(self
                    .passkey_login
                    .start_login(
                        tenant_id,
                        tenant.slug,
                        return_path.map(str::to_owned),
                        oauth_transaction_id,
                    )
                    .await?);
            }
            AuthConfig::Oidc(config) => config,
        };

        let (issuer, redirect_uri) = validate_config(&config, self.config.allow_insecure_loopback)?;
        let redirect_uri = tenant_redirect_uri(redirect_uri, &tenant.slug)?;

        let discovered = discovery::get_or_discover(
            self.provider_cache.as_ref(),
            &issuer,
            http_client,
            self.config.allow_insecure_loopback,
        )
        .await?;

        let client = CoreClient::from_provider_metadata(
            discovered.metadata,
            ClientId::new(config.client_id.clone()),
            Some(ClientSecret::new(config.client_secret.clone())),
        )
        .set_redirect_uri(redirect_uri.clone());
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let browser_binding = CsrfToken::new_random_len(32);

        let mut request = client
            .authorize_url(
                CoreAuthenticationFlow::AuthorizationCode,
                || CsrfToken::new_random_len(32),
                || Nonce::new_random_len(32),
            )
            .add_scope(Scope::new("email".into()))
            .add_scope(Scope::new("profile".into()))
            .set_pkce_challenge(challenge);

        if let Some(max_age) = config.max_age_seconds {
            request = request.set_max_age(Duration::from_secs(max_age));
        }

        let (authorization_url, state, nonce) = request.url();
        let return_path = match return_path {
            Some(path) if super::valid_return_path(path) => path.to_owned(),
            _ => "/".into(),
        };

        let created_at = Utc::now();
        let expires_at = created_at + chrono::Duration::minutes(10);
        let pending_login = PendingLogin {
            tenant_id,
            state: state.secret().clone(),
            nonce: nonce.secret().clone(),
            pkce_verifier: verifier.secret().clone(),
            browser_binding_hash: hash(browser_binding.secret()),
            expected_issuer: config.issuer_url.clone(),
            oidc_config_hash: config_hash(&config)?,
            redirect_uri: redirect_uri.as_str().into(),
            max_age_seconds: config.max_age_seconds,
            created_at,
            return_path,
            oauth_transaction_id,
            expires_at,
        };

        // Persist before exposing the URL. Secrets remain in tenant-scoped server storage.
        self.pending_login_repository
            .create(tenant_id, pending_login)
            .await?;

        Ok(TenantLogin {
            authorization_url,
            state,
            browser_binding,
            expires_at,
        })
    }
}

pub(super) fn validate_config(
    config: &TenantOidcConfig,
    allow_insecure_loopback: bool,
) -> Result<(IssuerUrl, RedirectUrl), AuthenticationServiceError> {
    let issuer = IssuerUrl::new(config.issuer_url.clone())
        .map_err(|_| AuthenticationServiceError::InvalidOidcConfiguration)?;
    let redirect_uri = RedirectUrl::new(config.redirect_uri.clone())
        .map_err(|_| AuthenticationServiceError::InvalidOidcConfiguration)?;

    if !is_allowed_oidc_url(issuer.url(), allow_insecure_loopback)
        || issuer.url().query().is_some()
        || !is_allowed_oidc_url(redirect_uri.url(), allow_insecure_loopback)
        || config.client_id.trim().is_empty()
        || config.client_secret.trim().is_empty()
    {
        return Err(AuthenticationServiceError::InvalidOidcConfiguration);
    }

    Ok((issuer, redirect_uri))
}

pub(super) fn client_auth_type(metadata: &OidcProviderMetadata) -> Option<AuthType> {
    match metadata.token_endpoint_auth_methods_supported() {
        None => Some(AuthType::BasicAuth),
        Some(methods) if methods.contains(&CoreClientAuthMethod::ClientSecretBasic) => {
            Some(AuthType::BasicAuth)
        }
        Some(methods) if methods.contains(&CoreClientAuthMethod::ClientSecretPost) => {
            Some(AuthType::RequestBody)
        }
        Some(_) => None,
    }
}

pub(super) fn validate_provider(
    metadata: &OidcProviderMetadata,
    allow_insecure_loopback: bool,
) -> Result<(), AuthenticationServiceError> {
    let supports_code = metadata
        .response_types_supported()
        .iter()
        .any(|types| types.as_slice() == [CoreResponseType::Code]);
    let supports_pkce = metadata
        .additional_metadata()
        .code_challenge_methods_supported
        .iter()
        .any(|method| method == "S256");
    let supports_grant = metadata
        .grant_types_supported()
        .as_ref()
        .is_none_or(|types| types.contains(&CoreGrantType::AuthorizationCode));
    let supports_client_auth = client_auth_type(metadata).is_some();

    if !supports_code
        || !supports_pkce
        || !supports_grant
        || !supports_client_auth
        || !is_allowed_oidc_url(
            metadata.authorization_endpoint().url(),
            allow_insecure_loopback,
        )
        || metadata
            .token_endpoint()
            .is_none_or(|endpoint| !is_allowed_oidc_url(endpoint.url(), allow_insecure_loopback))
        || metadata
            .userinfo_endpoint()
            .is_some_and(|endpoint| !is_allowed_oidc_url(endpoint.url(), allow_insecure_loopback))
    {
        return Err(AuthenticationServiceError::UnsupportedProvider);
    }

    Ok(())
}

pub(super) fn is_secure_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

pub(super) fn hash(value: impl AsRef<[u8]>) -> String {
    hex::encode(digest(&SHA256, value.as_ref()))
}

pub(super) fn config_hash(config: &TenantOidcConfig) -> Result<String, AuthenticationServiceError> {
    serde_json::to_vec(config)
        .map(hash)
        .map_err(|_| AuthenticationServiceError::InvalidOidcConfiguration)
}

pub(super) fn http_client(
    allow_insecure_loopback: bool,
) -> Result<reqwest::Client, AuthenticationServiceError> {
    reqwest::Client::builder()
        .https_only(!allow_insecure_loopback)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| AuthenticationServiceError::ProviderDiscovery)
}

struct DiscoveryClient<'a, C> {
    http_client: &'a C,
    allow_insecure_loopback: bool,
}

impl<'c, C> AsyncHttpClient<'c> for DiscoveryClient<'_, C>
where
    C: AsyncHttpClient<'c, Future: Send> + Sync,
{
    type Error = std::io::Error;
    type Future = futures::future::BoxFuture<'c, Result<openidconnect::HttpResponse, Self::Error>>;

    fn call(&'c self, request: HttpRequest) -> Self::Future {
        let allowed = Url::parse(&request.uri().to_string())
            .is_ok_and(|url| is_allowed_oidc_url(&url, self.allow_insecure_loopback));

        if !allowed {
            return Box::pin(std::future::ready(Err(std::io::Error::other(
                "insecure OIDC endpoint",
            ))));
        }

        let response = self.http_client.call(request);

        Box::pin(futures::TryFutureExt::map_err(response, |_| {
            std::io::Error::other("OIDC request failed")
        }))
    }
}

pub(super) async fn discover<C>(
    issuer: IssuerUrl,
    http_client: &C,
    allow_insecure_loopback: bool,
) -> Result<OidcProviderMetadata, AuthenticationServiceError>
where
    C: for<'c> AsyncHttpClient<'c, Future: Send> + Sync,
{
    let guarded_client = DiscoveryClient {
        http_client,
        allow_insecure_loopback,
    };

    OidcProviderMetadata::discover_async(issuer, &guarded_client)
        .await
        .map_err(|_| AuthenticationServiceError::ProviderDiscovery)
}

/// Resolves the tenant-scoped callback URI registered with the provider.
pub(super) fn tenant_redirect_uri(
    redirect_uri: RedirectUrl,
    tenant_slug: &TenantSlug,
) -> Result<RedirectUrl, AuthenticationServiceError> {
    let mut uri = redirect_uri.url().clone();

    if uri.query().is_some() {
        return Err(AuthenticationServiceError::InvalidOidcConfiguration);
    }

    let path = uri.path();

    if path == "/api/auth/callback" {
        uri.set_path(&format!("/t/{tenant_slug}/api/auth/callback"));
    } else if let Some(rest) = path.strip_prefix("/t/") {
        let path_slug = rest.split('/').next().unwrap_or_default();

        if path_slug != tenant_slug.as_ref() {
            return Err(AuthenticationServiceError::InvalidOidcConfiguration);
        }
    }

    RedirectUrl::new(uri.into()).map_err(|_| AuthenticationServiceError::InvalidOidcConfiguration)
}

pub(super) fn is_allowed_oidc_url(url: &Url, allow_insecure_loopback: bool) -> bool {
    is_secure_url(url)
        || (allow_insecure_loopback
            && url.scheme() == "http"
            && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none())
}
