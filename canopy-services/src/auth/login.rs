use std::time::Duration;

use canopy_server_repositories::{
    pending_login::PendingLogin,
    tenant::{AuthConfig, TenantId, TenantOidcConfig},
};
use chrono::{DateTime, Utc};
use openidconnect::{
    AdditionalProviderMetadata, AsyncHttpClient, ClientId, ClientSecret, CsrfToken, HttpRequest,
    IssuerUrl, Nonce, PkceCodeChallenge, ProviderMetadata, RedirectUrl, Scope,
    core::{
        CoreAuthDisplay, CoreAuthenticationFlow, CoreClaimName, CoreClaimType, CoreClient,
        CoreClientAuthMethod, CoreGrantType, CoreJsonWebKey, CoreJweContentEncryptionAlgorithm,
        CoreJweKeyManagementAlgorithm, CoreResponseMode, CoreResponseType,
        CoreSubjectIdentifierType,
    },
    reqwest,
    url::Url,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{AuthService, AuthServiceError};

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

#[derive(Clone, Debug, Deserialize, Serialize)]
struct PkceProviderMetadata {
    #[serde(default)]
    code_challenge_methods_supported: Vec<String>,
}

impl AdditionalProviderMetadata for PkceProviderMetadata {}

type OidcProviderMetadata = ProviderMetadata<
    PkceProviderMetadata,
    CoreAuthDisplay,
    CoreClientAuthMethod,
    CoreClaimName,
    CoreClaimType,
    CoreGrantType,
    CoreJweContentEncryptionAlgorithm,
    CoreJweKeyManagementAlgorithm,
    CoreJsonWebKey,
    CoreResponseMode,
    CoreResponseType,
    CoreSubjectIdentifierType,
>;

impl AuthService {
    /// Start a tenant-scoped Authorization Code + S256 PKCE transaction.
    /// The route parses the path parameter as TenantId before calling this method, sets
    /// the browser-binding cookie, and returns the URL or a redirect with Cache-Control: no-store.
    /// Tenant OIDC settings must be managed by trusted administrators, since discovery
    /// contacts their configured issuer and its advertised JWKS endpoint.
    pub async fn login_tenant(&self, tenant_id: TenantId) -> Result<TenantLogin, AuthServiceError> {
        let http_client = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| AuthServiceError::ProviderDiscovery)?;

        self.login_tenant_with_http_client(tenant_id, &http_client)
            .await
    }

    async fn login_tenant_with_http_client<C>(
        &self,
        tenant_id: TenantId,
        http_client: &C,
    ) -> Result<TenantLogin, AuthServiceError>
    where
        C: for<'c> AsyncHttpClient<'c>,
    {
        let tenant = self
            .tenant_repository
            .get(tenant_id)
            .await?
            .ok_or(AuthServiceError::TenantNotFound)?;

        let AuthConfig::Oidc(config) = tenant.auth else {
            return Err(AuthServiceError::TenantDisabled);
        };

        let (issuer, redirect_uri) = validate_config(&config)?;

        // Check both discovery and JWKS requests before sending them. Never follow redirects.
        let guarded_client = |request: HttpRequest| async move {
            let url = Url::parse(&request.uri().to_string())
                .map_err(|_| std::io::Error::other("invalid OIDC endpoint"))?;

            if !is_secure_url(&url) {
                return Err(std::io::Error::other("insecure OIDC endpoint"));
            }

            http_client
                .call(request)
                .await
                .map_err(|_| std::io::Error::other("OIDC request failed"))
        };

        let metadata = OidcProviderMetadata::discover_async(issuer, &guarded_client)
            .await
            .map_err(|_| AuthServiceError::ProviderDiscovery)?;

        validate_provider(&metadata)?;

        let client = CoreClient::from_provider_metadata(
            metadata,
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
        let created_at = Utc::now();
        let expires_at = created_at + chrono::Duration::minutes(10);
        let pending_login = PendingLogin {
            state: state.secret().clone(),
            nonce: nonce.secret().clone(),
            pkce_verifier: verifier.secret().clone(),
            browser_binding_hash: hash(browser_binding.secret()),
            expected_issuer: config.issuer_url.clone(),
            oidc_config_hash: config_hash(&config)?,
            redirect_uri: redirect_uri.as_str().into(),
            max_age_seconds: config.max_age_seconds,
            created_at,
            return_path: "/".into(),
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

fn validate_config(
    config: &TenantOidcConfig,
) -> Result<(IssuerUrl, RedirectUrl), AuthServiceError> {
    let issuer = IssuerUrl::new(config.issuer_url.clone())
        .map_err(|_| AuthServiceError::InvalidOidcConfiguration)?;
    let redirect_uri = RedirectUrl::new(config.redirect_uri.clone())
        .map_err(|_| AuthServiceError::InvalidOidcConfiguration)?;

    if !is_secure_url(issuer.url())
        || issuer.url().query().is_some()
        || !is_secure_url(redirect_uri.url())
        || config.client_id.trim().is_empty()
        || config.client_secret.trim().is_empty()
    {
        return Err(AuthServiceError::InvalidOidcConfiguration);
    }

    Ok((issuer, redirect_uri))
}

fn validate_provider(metadata: &OidcProviderMetadata) -> Result<(), AuthServiceError> {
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
    let supports_client_auth = metadata
        .token_endpoint_auth_methods_supported()
        .as_ref()
        .is_none_or(|methods| methods.contains(&CoreClientAuthMethod::ClientSecretBasic));

    if !supports_code
        || !supports_pkce
        || !supports_grant
        || !supports_client_auth
        || !is_secure_url(metadata.authorization_endpoint().url())
        || metadata
            .token_endpoint()
            .is_none_or(|endpoint| !is_secure_url(endpoint.url()))
    {
        return Err(AuthServiceError::UnsupportedProvider);
    }

    Ok(())
}

fn is_secure_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

fn hash(value: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(value))
}

fn config_hash(config: &TenantOidcConfig) -> Result<String, AuthServiceError> {
    serde_json::to_vec(config)
        .map(hash)
        .map_err(|_| AuthServiceError::InvalidOidcConfiguration)
}
