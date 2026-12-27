use std::time::Duration;

use aws_lc_rs::constant_time::verify_slices_are_equal;
use canopy_server_repositories::{
    pending_login::PendingLogin,
    tenant::{AuthConfig, Tenant, TenantId, TenantOidcConfig, TenantSlug},
    users::{HumanDetails, OIDCInfo, UserId},
};
use chrono::{DateTime, Utc};
use futures::{StreamExt, TryStreamExt};
use openidconnect::{
    AccessTokenHash, AsyncHttpClient, AuthorizationCode, ClientId, ClientSecret, Nonce,
    OAuth2TokenResponse, PkceCodeVerifier, RequestTokenError, SignatureVerificationError,
    TokenResponse,
    core::{CoreClient, CoreJwsSigningAlgorithm, CoreUserInfoClaims},
};
use reqwest::header;
use url::Url;

use crate::{
    object_storage::{ObjectStorageError, ObjectStream},
    user::{MAX_PROFILE_IMAGE_BYTES, ProfileImageMediaType, UserProfileImageKey},
    utils::http::{CanopyHttpClient, HttpConfig},
};

use super::{
    AuthenticationService, AuthenticationServiceError,
    discovery::{self, OidcProviderMetadata},
    login,
};

const PROFILE_IMAGE_TIMEOUT: Duration = Duration::from_secs(5);

#[cfg(test)]
mod tests;

/// Untrusted callback input. The service validates it against the stored transaction.
pub struct LoginCallback {
    pub state: String,
    pub code: Option<String>,
    pub issuer: Option<String>,
    pub error: Option<String>,
    pub browser_binding: Option<String>,
}

/// Server-only session result. The HTTP adapter delivers this token in a protected cookie.
pub struct LoginSession {
    pub tenant_slug: String,
    pub token: String,
    pub expires_at: DateTime<Utc>,
    pub state: String,
    pub return_path: String,
}

/// Server-only OAuth broker login result bound to a pending OAuth authorization transaction.
pub struct OAuthLoginResult {
    pub tenant_id: TenantId,
    pub tenant_slug: String,
    pub user_id: UserId,
    pub state: String,
    pub oauth_transaction_id: uuid::Uuid,
}

/// Outcome of completing an upstream OIDC callback.
pub enum CallbackOutcome {
    WebSession(LoginSession),
    OAuthLogin(OAuthLoginResult),
}

impl AuthenticationService {
    #[tracing::instrument(skip_all, fields(tenant = %tenant_slug))]
    pub async fn callback_tenant(
        &self,
        tenant_slug: &str,
        callback: LoginCallback,
    ) -> Result<CallbackOutcome, AuthenticationServiceError> {
        let http_client = login::http_client(self.config.allow_insecure_loopback)?;

        self.callback_tenant_with_http_client(tenant_slug, callback, &http_client)
            .await
    }

    async fn callback_tenant_with_http_client<C>(
        &self,
        tenant_slug: &str,
        callback: LoginCallback,
        http_client: &C,
    ) -> Result<CallbackOutcome, AuthenticationServiceError>
    where
        C: for<'c> AsyncHttpClient<'c, Future: Send> + Sync,
    {
        let tenant_slug = TenantSlug::try_from(tenant_slug.to_owned())
            .map_err(|_| AuthenticationServiceError::InvalidTenantSlug)?;

        if !valid_login_secret(&callback.state)
            || !callback
                .browser_binding
                .as_deref()
                .is_some_and(valid_login_secret)
        {
            return Err(AuthenticationServiceError::InvalidLoginTransaction);
        }

        let tenant = self
            .tenant_repository
            .get_by_slug(&tenant_slug)
            .await?
            .ok_or(AuthenticationServiceError::TenantNotFound)?;

        let tenant_id = tenant.id;

        // Consuming is atomic and irreversible, including failed validations and provider errors.
        let pending = self
            .pending_login_repository
            .consume(tenant_id, &callback.state)
            .await?
            .ok_or(AuthenticationServiceError::InvalidLoginTransaction)?;

        validate_transaction(tenant_id, &callback, &pending, Utc::now())?;

        let (_, config) = self.validate_login_config(&tenant, &pending)?;

        // Reject an explicit issuer mismatch before any code or credentials are sent.
        if callback
            .issuer
            .as_deref()
            .is_some_and(|issuer| issuer != pending.expected_issuer.as_str())
        {
            return Err(AuthenticationServiceError::InvalidAuthorizationResponse);
        }

        let code = match (callback.code, callback.error) {
            (Some(code), None) if !code.is_empty() => code,
            (None, Some(error)) if !error.is_empty() => {
                return Err(AuthenticationServiceError::AuthorizationDenied);
            }
            _ => return Err(AuthenticationServiceError::InvalidAuthorizationResponse),
        };

        let (issuer, redirect_uri) =
            login::validate_config(&config, self.config.allow_insecure_loopback)?;

        let redirect_uri = login::tenant_redirect_uri(redirect_uri, &tenant.slug)?;

        let discovered = discovery::get_or_discover(
            self.provider_cache.as_ref(),
            &issuer,
            http_client,
            self.config.allow_insecure_loopback,
        )
        .await?;

        // RFC 9207 §2.4 requires `iss` when advertised by the provider.
        if discovered
            .metadata
            .additional_metadata()
            .authorization_response_iss_parameter_supported
            && callback.issuer.is_none()
        {
            return Err(AuthenticationServiceError::InvalidAuthorizationResponse);
        }

        let client = build_client(&config, discovered.metadata, redirect_uri.clone())?;

        let tokens = client
            .exchange_code(AuthorizationCode::new(code))
            .map_err(|_| AuthenticationServiceError::InvalidOidcConfiguration)?
            .set_pkce_verifier(PkceCodeVerifier::new(pending.pkce_verifier.clone()))
            .request_async(http_client)
            .await
            .map_err(|error| match error {
                RequestTokenError::ServerResponse(_) => {
                    AuthenticationServiceError::InvalidAuthorizationResponse
                }
                _ => AuthenticationServiceError::ProviderTokenRequest,
            })?;

        let id_token = tokens
            .id_token()
            .ok_or(AuthenticationServiceError::InvalidIdentityToken)?;
        let now = Utc::now();
        let created_at = pending.created_at;
        let nonce = Nonce::new(pending.nonce.clone());

        let client = if discovered.from_cache {
            let verifier = build_id_token_verifier(&client, created_at, now);
            let missing_key = matches!(
                id_token.signing_key(&verifier),
                Err(SignatureVerificationError::NoMatchingKey
                    | SignatureVerificationError::AmbiguousKeyId(_))
            );

            drop(verifier);

            if missing_key {
                let refreshed = discovery::refresh(
                    self.provider_cache.as_ref(),
                    &issuer,
                    http_client,
                    self.config.allow_insecure_loopback,
                )
                .await?;

                build_client(&config, refreshed, redirect_uri)?
            } else {
                client
            }
        } else {
            client
        };

        let verifier = build_id_token_verifier(&client, created_at, now);

        let claims = id_token.claims(&verifier, &nonce).map_err(|error| {
            tracing::warn!(%error, "OIDC ID token verification failed");

            AuthenticationServiceError::InvalidIdentityToken
        })?;

        // openidconnect intentionally leaves authorized-party policy to the caller.
        if claims
            .authorized_party()
            .is_some_and(|party| party.as_str() != config.client_id)
            || (claims.audiences().len() > 1 && claims.authorized_party().is_none())
        {
            return Err(AuthenticationServiceError::InvalidIdentityToken);
        }

        if let Some(expected_hash) = claims.access_token_hash() {
            let actual_hash = AccessTokenHash::from_token(
                tokens.access_token(),
                id_token
                    .signing_alg()
                    .map_err(|_| AuthenticationServiceError::InvalidIdentityToken)?,
                id_token
                    .signing_key(&verifier)
                    .map_err(|_| AuthenticationServiceError::InvalidIdentityToken)?,
            )
            .map_err(|_| AuthenticationServiceError::InvalidIdentityToken)?;

            if &actual_hash != expected_hash {
                return Err(AuthenticationServiceError::InvalidIdentityToken);
            }
        }

        let authentication_time = match claims.auth_time() {
            Some(auth_time) => {
                validate_authentication_time(&pending, auth_time, now)?;

                if auth_time > claims.issue_time() + chrono::Duration::seconds(60) {
                    return Err(AuthenticationServiceError::InvalidIdentityToken);
                }

                auth_time
            }
            None if pending.max_age_seconds.is_some() => {
                tracing::warn!("OIDC provider omitted the required auth_time claim");

                return Err(AuthenticationServiceError::InvalidIdentityToken);
            }
            None => claims.issue_time(),
        };

        if claims.subject().as_str().is_empty() {
            return Err(AuthenticationServiceError::InvalidIdentityToken);
        }

        let identity = OIDCInfo {
            issuer: claims.issuer().as_str().into(),
            subject: claims.subject().as_str().into(),
        };
        let mut email = claims.email().map(|email| email.as_str().to_owned());
        let mut email_verified = claims.email_verified().unwrap_or(false);
        let mut display_name = claims
            .name()
            .and_then(|name| name.get(None))
            .map(|value| value.as_str().to_owned());
        let mut picture_url = claims
            .picture()
            .and_then(|picture| picture.get(None))
            .map(|value| value.as_str().to_owned());

        if email.is_none() {
            // The crate checks that UserInfo's subject matches the verified ID token's subject.
            let info: CoreUserInfoClaims = client
                .user_info(
                    tokens.access_token().clone(),
                    Some(claims.subject().clone()),
                )
                .map_err(|_| AuthenticationServiceError::InvalidIdentityToken)?
                .request_async(http_client)
                .await
                .map_err(|_| AuthenticationServiceError::InvalidIdentityToken)?;

            email = info.email().map(|email| email.as_str().to_owned());
            email_verified = info.email_verified().unwrap_or(false);
            display_name = info
                .name()
                .and_then(|name| name.get(None))
                .map(|value| value.as_str().to_owned());
            picture_url = info
                .picture()
                .and_then(|picture| picture.get(None))
                .map(|value| value.as_str().to_owned());
        }

        let email = email
            .filter(|email| !email.trim().is_empty())
            .ok_or(AuthenticationServiceError::InvalidIdentityToken)?;
        let display_name = display_name.unwrap_or_else(|| email.clone());

        let details = HumanDetails {
            email,
            email_verified,
        };

        let user = self
            .get_or_create_user(tenant_id, identity, display_name, details)
            .await?;

        if let Some(picture_url) = picture_url {
            self.cache_profile_image(tenant_id, user.id, &picture_url)
                .await;
        }

        // Recheck after upstream I/O and user commit so disabled/reconfigured tenants get no session.
        let (tenant_slug, _) = self.current_login_config(tenant_id, &pending).await?;

        if let Some(oauth_transaction_id) = pending.oauth_transaction_id {
            tracing::info!(
                %tenant_id,
                user_id = %user.id,
                %oauth_transaction_id,
                "completed OIDC login for OAuth transaction"
            );

            return Ok(CallbackOutcome::OAuthLogin(OAuthLoginResult {
                tenant_id,
                tenant_slug,
                user_id: user.id,
                state: pending.state,
                oauth_transaction_id,
            }));
        }

        let (token, expires_at) = self
            .session_issuer
            .issue(
                tenant_id,
                user.id,
                pending.expected_issuer,
                authentication_time,
            )
            .await?;

        tracing::info!(%tenant_id, user_id = %user.id, "completed OIDC login");

        Ok(CallbackOutcome::WebSession(LoginSession {
            tenant_slug,
            token,
            expires_at,
            state: pending.state,
            return_path: pending.return_path,
        }))
    }

    async fn current_login_config(
        &self,
        tenant_id: TenantId,
        pending: &PendingLogin,
    ) -> Result<(String, TenantOidcConfig), AuthenticationServiceError> {
        let tenant = self
            .tenant_repository
            .get(tenant_id)
            .await?
            .ok_or(AuthenticationServiceError::TenantNotFound)?;

        self.validate_login_config(&tenant, pending)
    }

    fn validate_login_config(
        &self,
        tenant: &Tenant,
        pending: &PendingLogin,
    ) -> Result<(String, TenantOidcConfig), AuthenticationServiceError> {
        let tenant_slug = tenant.slug.to_string();

        let AuthConfig::Oidc(config) = &tenant.auth else {
            return Err(AuthenticationServiceError::TenantDisabled);
        };

        let (_, redirect_uri) =
            login::validate_config(config, self.config.allow_insecure_loopback)?;

        let redirect_uri = login::tenant_redirect_uri(redirect_uri, &tenant.slug)?;

        if login::config_hash(config)? != pending.oidc_config_hash
            || config.issuer_url != pending.expected_issuer
            || redirect_uri.as_str() != pending.redirect_uri
            || config.max_age_seconds != pending.max_age_seconds
        {
            return Err(AuthenticationServiceError::InvalidLoginTransaction);
        }

        Ok((tenant_slug, config.clone()))
    }

    async fn cache_profile_image(&self, tenant_id: TenantId, user_id: UserId, picture_url: &str) {
        let Ok(url) = Url::parse(picture_url) else {
            tracing::warn!(%tenant_id, %user_id, "ignoring invalid OIDC picture URL");

            return;
        };

        if !login::is_allowed_oidc_url(&url, self.config.allow_insecure_loopback) {
            tracing::warn!(%tenant_id, %user_id, "ignoring disallowed OIDC picture URL");

            return;
        }

        let http_client = match CanopyHttpClient::new(
            HttpConfig::builder()
                .timeout(PROFILE_IMAGE_TIMEOUT)
                .allow_insecure_loopback(self.config.allow_insecure_loopback)
                .build(),
        ) {
            Ok(client) => client,
            Err(error) => {
                tracing::warn!(%tenant_id, %user_id, %error, "failed to build OIDC profile image HTTP client");

                return;
            }
        };

        let response = match http_client
            .get(url.as_str())
            .header(header::ACCEPT, "image/*")
            .send()
            .await
        {
            Ok(response) => response,
            Err(error) => {
                tracing::warn!(%tenant_id, %user_id, %error, "failed to fetch OIDC profile image");

                return;
            }
        };

        self.store_profile_image_response(tenant_id, user_id, response)
            .await;
    }

    async fn store_profile_image_response(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        response: reqwest::Response,
    ) {
        if !response.status().is_success() {
            tracing::warn!(
                %tenant_id,
                %user_id,
                status = %response.status(),
                "OIDC profile image request returned non-success status"
            );

            return;
        }

        let Some(content_type) = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| ProfileImageMediaType::try_from(value).ok())
        else {
            tracing::warn!(%tenant_id, %user_id, "OIDC profile image response lacked a supported raster image content-type");

            return;
        };

        let content_length = response.content_length();

        if content_length == Some(0) {
            tracing::warn!(%tenant_id, %user_id, "OIDC profile image response was empty");

            return;
        }

        let body = response
            .bytes_stream()
            .map_err(|error| ObjectStorageError::Storage(error.into()))
            .boxed();

        let stream = ObjectStream::new(content_type, content_length, body)
            .with_max_bytes(MAX_PROFILE_IMAGE_BYTES);

        let key = UserProfileImageKey::new(tenant_id, user_id).into();

        if let Err(error) = self.profile_storage.put(&key, stream).await {
            tracing::warn!(%tenant_id, %user_id, %error, "failed to store OIDC profile image");
        }
    }
}

pub fn valid_login_secret(value: &str) -> bool {
    value.len() == 43
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn validate_transaction(
    tenant_id: TenantId,
    callback: &LoginCallback,
    pending: &PendingLogin,
    now: DateTime<Utc>,
) -> Result<(), AuthenticationServiceError> {
    let binding = callback
        .browser_binding
        .as_deref()
        .ok_or(AuthenticationServiceError::InvalidLoginTransaction)?;

    if pending.tenant_id != tenant_id
        || verify_slices_are_equal(pending.state.as_bytes(), callback.state.as_bytes()).is_err()
        || verify_slices_are_equal(
            pending.browser_binding_hash.as_bytes(),
            login::hash(binding).as_bytes(),
        )
        .is_err()
        || pending.expires_at <= now
        || pending.created_at > now + chrono::Duration::seconds(60)
        || !valid_return_path(&pending.return_path)
    {
        return Err(AuthenticationServiceError::InvalidLoginTransaction);
    }

    Ok(())
}

pub fn valid_return_path(path: &str) -> bool {
    path.starts_with('/')
        && !path.starts_with("//")
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
}

fn validate_authentication_time(
    pending: &PendingLogin,
    authentication_time: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<(), AuthenticationServiceError> {
    if authentication_time.timestamp() < 0
        || authentication_time > now + chrono::Duration::seconds(60)
    {
        return Err(AuthenticationServiceError::InvalidIdentityToken);
    }

    if let Some(max_age) = pending.max_age_seconds {
        let reference = if max_age == 0 {
            pending.created_at
        } else {
            now
        };
        let age = reference
            .signed_duration_since(authentication_time)
            .num_seconds();

        if age
            > i64::try_from(max_age)
                .unwrap_or(i64::MAX)
                .saturating_add(60)
        {
            return Err(AuthenticationServiceError::InvalidIdentityToken);
        }
    }

    Ok(())
}

fn build_client(
    config: &TenantOidcConfig,
    metadata: OidcProviderMetadata,
    redirect_uri: openidconnect::RedirectUrl,
) -> Result<
    openidconnect::core::CoreClient<
        openidconnect::EndpointSet,
        openidconnect::EndpointNotSet,
        openidconnect::EndpointNotSet,
        openidconnect::EndpointNotSet,
        openidconnect::EndpointMaybeSet,
        openidconnect::EndpointMaybeSet,
    >,
    AuthenticationServiceError,
> {
    let auth_type = login::client_auth_type(&metadata)
        .ok_or(AuthenticationServiceError::UnsupportedProvider)?;

    Ok(CoreClient::from_provider_metadata(
        metadata,
        ClientId::new(config.client_id.clone()),
        Some(ClientSecret::new(config.client_secret.clone())),
    )
    .set_auth_type(auth_type)
    .set_redirect_uri(redirect_uri))
}

fn build_id_token_verifier<'a>(
    client: &'a openidconnect::core::CoreClient<
        openidconnect::EndpointSet,
        openidconnect::EndpointNotSet,
        openidconnect::EndpointNotSet,
        openidconnect::EndpointNotSet,
        openidconnect::EndpointMaybeSet,
        openidconnect::EndpointMaybeSet,
    >,
    created_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> openidconnect::core::CoreIdTokenVerifier<'a> {
    client
        .id_token_verifier()
        .set_allowed_algs([
            CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
            CoreJwsSigningAlgorithm::RsaSsaPssSha256,
            CoreJwsSigningAlgorithm::EcdsaP256Sha256,
            CoreJwsSigningAlgorithm::EcdsaP384Sha384,
            CoreJwsSigningAlgorithm::EdDsa,
        ])
        .set_issue_time_verifier_fn(move |issued_at| {
            if issued_at > now + chrono::Duration::seconds(60)
                || issued_at < created_at - chrono::Duration::seconds(60)
            {
                return Err("ID token issue time is outside this login transaction".into());
            }

            Ok(())
        })
}
