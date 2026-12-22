use aws_lc_rs::constant_time::verify_slices_are_equal;
use canopy_server_repositories::{
    pending_login::PendingLogin,
    tenant::{AuthConfig, TenantId, TenantOidcConfig},
    users::{HumanDetails, OIDCInfo},
};
use chrono::{DateTime, Utc};
use openidconnect::{
    AccessTokenHash, AsyncHttpClient, AuthorizationCode, ClientId, ClientSecret, Nonce,
    OAuth2TokenResponse, PkceCodeVerifier, RequestTokenError, TokenResponse,
    core::{CoreClient, CoreJwsSigningAlgorithm, CoreUserInfoClaims},
};

use super::{AuthenticationService, AuthenticationServiceError, login};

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

impl AuthenticationService {
    pub async fn callback_tenant(
        &self,
        tenant_id: TenantId,
        callback: LoginCallback,
    ) -> Result<LoginSession, AuthenticationServiceError> {
        let http_client = login::http_client(self.allow_insecure_loopback)?;

        self.callback_tenant_with_http_client(tenant_id, callback, &http_client)
            .await
    }

    async fn callback_tenant_with_http_client<C>(
        &self,
        tenant_id: TenantId,
        callback: LoginCallback,
        http_client: &C,
    ) -> Result<LoginSession, AuthenticationServiceError>
    where
        C: for<'c> AsyncHttpClient<'c, Future: Send> + Sync,
    {
        if !valid_login_secret(&callback.state)
            || !callback
                .browser_binding
                .as_deref()
                .is_some_and(valid_login_secret)
        {
            return Err(AuthenticationServiceError::InvalidLoginTransaction);
        }

        // Consuming is atomic and irreversible, including failed validations and provider errors.
        let pending = self
            .pending_login_repository
            .consume(tenant_id, &callback.state)
            .await?
            .ok_or(AuthenticationServiceError::InvalidLoginTransaction)?;

        validate_transaction(tenant_id, &callback, &pending, Utc::now())?;

        let (_, config) = self.current_login_config(tenant_id, &pending).await?;

        // RFC 9207 issuer identification is checked before any code or credentials are sent.
        if callback.issuer.as_deref() != Some(pending.expected_issuer.as_str()) {
            return Err(AuthenticationServiceError::InvalidAuthorizationResponse);
        }

        let code = match (callback.code, callback.error) {
            (Some(code), None) if !code.is_empty() => code,
            (None, Some(error)) if !error.is_empty() => {
                return Err(AuthenticationServiceError::AuthorizationDenied);
            }
            _ => return Err(AuthenticationServiceError::InvalidAuthorizationResponse),
        };
        let (issuer, redirect_uri) = login::validate_config(&config, self.allow_insecure_loopback)?;
        let redirect_uri = login::tenant_redirect_uri(redirect_uri, tenant_id)?;
        let metadata = login::discover(issuer, http_client, self.allow_insecure_loopback).await?;

        login::validate_provider(&metadata, self.allow_insecure_loopback)?;

        let client = CoreClient::from_provider_metadata(
            metadata,
            ClientId::new(config.client_id.clone()),
            Some(ClientSecret::new(config.client_secret.clone())),
        )
        .set_redirect_uri(redirect_uri);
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
        let verifier = client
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
            });
        let nonce = Nonce::new(pending.nonce.clone());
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

        let authentication_time = claims.auth_time().ok_or_else(|| {
            tracing::warn!("OIDC provider omitted the required auth_time claim");

            AuthenticationServiceError::InvalidIdentityToken
        })?;

        validate_authentication_time(&pending, authentication_time, now)?;

        if claims.subject().as_str().is_empty()
            || authentication_time > claims.issue_time() + chrono::Duration::seconds(60)
        {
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
        let mut avatar_url = claims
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
            avatar_url = info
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
            avatar_url,
        };

        let user = self
            .get_or_create_user(tenant_id, identity, display_name, details)
            .await?;

        // Recheck after upstream I/O and user commit so disabled/reconfigured tenants get no session.
        let (tenant_slug, _) = self.current_login_config(tenant_id, &pending).await?;

        let (token, expires_at) = self
            .session_tokens
            .issue(
                tenant_id,
                user.id,
                pending.expected_issuer,
                authentication_time,
            )
            .await?;

        Ok(LoginSession {
            tenant_slug,
            token,
            expires_at,
            state: pending.state,
            return_path: pending.return_path,
        })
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

        let tenant_slug = tenant.slug.to_string();

        let AuthConfig::Oidc(config) = tenant.auth else {
            return Err(AuthenticationServiceError::TenantDisabled);
        };
        let (_, redirect_uri) = login::validate_config(&config, self.allow_insecure_loopback)?;
        let redirect_uri = login::tenant_redirect_uri(redirect_uri, tenant_id)?;

        if login::config_hash(&config)? != pending.oidc_config_hash
            || config.issuer_url != pending.expected_issuer
            || redirect_uri.as_str() != pending.redirect_uri
            || config.max_age_seconds != pending.max_age_seconds
        {
            return Err(AuthenticationServiceError::InvalidLoginTransaction);
        }

        Ok((tenant_slug, config))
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
