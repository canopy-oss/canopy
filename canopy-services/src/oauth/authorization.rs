use std::sync::Arc;

use aws_lc_rs::constant_time::verify_slices_are_equal;
use canopy_server_repositories::{
    oauth::{
        OAuthAccessToken, OAuthAuthorizationCode, OAuthGrant, OAuthGrantId, OAuthRefreshToken,
        OAuthRepository, PendingOAuthAuthorization,
    },
    tenant::{AuthConfig, TenantId, TenantRepository},
    users::{User, UserId, UserRepository, UserStatus},
};
use chrono::{DateTime, Duration, Utc};
use openidconnect::{AccessToken, RefreshToken};
use uuid::Uuid;

use super::{
    AuthorizationRedirect, AuthorizationRequest, ClientIdUrl, ClientMetadataResolver,
    CodeTokenRequest, ConsentDetails, IssuedTokens, OAuthConfig, OAuthError, RedirectUri,
    RefreshTokenRequest, ResourceUri, ScopeSet, StartedAuthorization,
    tokens::{PkceChallenge, Secret},
};

const MAX_STATE_BYTES: usize = 512;

/// Authorization server service for OAuth 2.1 consent, code exchange, refresh, and revocation.
pub struct OAuthAuthorizationService {
    config: OAuthConfig,
    oauth_repository: Arc<dyn OAuthRepository>,
    user_repository: Arc<dyn UserRepository>,
    tenant_repository: Arc<dyn TenantRepository>,
    client_resolver: Arc<dyn ClientMetadataResolver>,
}

impl OAuthAuthorizationService {
    pub fn new(
        config: OAuthConfig,
        oauth_repository: Arc<dyn OAuthRepository>,
        user_repository: Arc<dyn UserRepository>,
        tenant_repository: Arc<dyn TenantRepository>,
        client_resolver: Arc<dyn ClientMetadataResolver>,
    ) -> Self {
        Self {
            config,
            oauth_repository,
            user_repository,
            tenant_repository,
            client_resolver,
        }
    }

    pub fn config(&self) -> &OAuthConfig {
        &self.config
    }

    pub async fn start_authorization(
        &self,
        request: AuthorizationRequest,
    ) -> Result<StartedAuthorization, OAuthError> {
        let redirect_uri: RedirectUri = request.redirect_uri.parse()?;

        let metadata = self.client_resolver.resolve(&request.client_id).await?;

        let redirect_allowed = metadata.redirect_uris.iter().any(|registered| {
            registered
                .parse::<RedirectUri>()
                .is_ok_and(|registered| redirect_uri.matches_registered(&registered))
        });

        if !redirect_allowed {
            return Err(OAuthError::InvalidRedirectUri);
        }

        if let Some(state) = &request.state
            && (state.len() > MAX_STATE_BYTES || state.chars().any(char::is_control))
        {
            return Err(self.redirect_error(
                &redirect_uri,
                "invalid_request",
                "invalid state parameter",
                None,
            ));
        }

        if request.response_type != "code" {
            return Err(self.redirect_error(
                &redirect_uri,
                "unsupported_response_type",
                "only response_type=code is supported",
                request.state.as_deref(),
            ));
        }

        let Some(challenge) = (request.code_challenge_method == "S256")
            .then(|| PkceChallenge::parse(request.code_challenge).ok())
            .flatten()
        else {
            return Err(self.redirect_error(
                &redirect_uri,
                "invalid_request",
                "code_challenge with S256 is required",
                request.state.as_deref(),
            ));
        };

        let resource = match self.resolve_resource(request.resource.as_deref()) {
            Ok(resource) => resource,
            Err(_) => {
                return Err(self.redirect_error(
                    &redirect_uri,
                    "invalid_target",
                    "requested resource is not supported",
                    request.state.as_deref(),
                ));
            }
        };

        let scopes = match self.resolve_scopes(request.scope.as_deref()) {
            Ok(scopes) => scopes,
            Err(_) => {
                return Err(self.redirect_error(
                    &redirect_uri,
                    "invalid_scope",
                    "requested scope is not supported",
                    request.state.as_deref(),
                ));
            }
        };

        let now = Utc::now();
        let expires_at = now + Duration::seconds(self.config.pending_authorization_ttl_seconds);
        let browser_binding = Secret::generate(32);

        let _ = self
            .oauth_repository
            .delete_expired_pending_authorizations(now)
            .await;

        let pending = PendingOAuthAuthorization {
            id: Uuid::new_v4(),
            client_id: metadata.client_id,
            client_name: metadata.client_name,
            redirect_uri: redirect_uri.as_str().to_owned(),
            state: request.state,
            code_challenge: challenge.into_string(),
            resource,
            scopes,
            browser_binding_hash: browser_binding.sha256_hex(),
            reviewed_tenant_id: None,
            reviewed_user_id: None,
            reviewed_session_id: None,
            created_at: now,
            expires_at,
        };

        let created = self
            .oauth_repository
            .create_pending_authorization(pending)
            .await?;

        Ok(StartedAuthorization {
            transaction_id: created.id,
            browser_binding: browser_binding.into_string(),
            expires_at: created.expires_at,
        })
    }

    pub async fn get_consent_details(
        &self,
        transaction_id: Uuid,
        browser_binding: &str,
        tenant_id: TenantId,
        user_id: UserId,
        session_id: Uuid,
    ) -> Result<ConsentDetails, OAuthError> {
        let pending = self
            .oauth_repository
            .get_pending_authorization(transaction_id)
            .await?
            .ok_or(OAuthError::InvalidTransaction)?;

        validate_pending(&pending, browser_binding, Utc::now())?;

        let (tenant_slug, user) = self.load_active_account(tenant_id, user_id).await?;

        self.oauth_repository
            .bind_pending_authorization_account(transaction_id, tenant_id, user_id, session_id)
            .await?;

        let client_host = ClientIdUrl::parse_with_loopback(&pending.client_id, true)
            .map(|url| url.host_display())
            .unwrap_or_default();

        let redirect_uri = pending.redirect_uri.parse::<RedirectUri>().ok();

        let redirect_host = redirect_uri
            .as_ref()
            .map(RedirectUri::host_display)
            .unwrap_or_default();

        let redirect_is_loopback = redirect_uri.as_ref().is_some_and(RedirectUri::is_loopback);

        Ok(ConsentDetails {
            transaction_id: pending.id,
            client_id: pending.client_id,
            client_name: pending.client_name,
            client_host,
            redirect_host,
            redirect_is_loopback,
            resource: pending.resource,
            scopes: pending.scopes,
            tenant_slug,
            user_display_name: user.profile.display_name,
            user_email: user.profile.email,
        })
    }

    pub async fn approve_authorization(
        &self,
        transaction_id: Uuid,
        browser_binding: &str,
        tenant_id: TenantId,
        user_id: UserId,
        session_id: Uuid,
    ) -> Result<AuthorizationRedirect, OAuthError> {
        let pending = self
            .oauth_repository
            .get_pending_authorization(transaction_id)
            .await?
            .ok_or(OAuthError::InvalidTransaction)?;

        let now = Utc::now();

        validate_pending(&pending, browser_binding, now)?;

        let matches_reviewed = pending.reviewed_tenant_id == Some(tenant_id)
            && pending.reviewed_user_id == Some(user_id)
            && pending.reviewed_session_id == Some(session_id);

        if !matches_reviewed {
            return Err(OAuthError::SessionChanged);
        }

        let consumed = self
            .oauth_repository
            .delete_pending_authorization(transaction_id)
            .await?
            .ok_or(OAuthError::InvalidTransaction)?;

        self.load_active_account(tenant_id, user_id).await?;

        let _ = self
            .oauth_repository
            .delete_expired_unredeemed_codes(now)
            .await;

        let raw_code = Secret::generate(32);

        let code = OAuthAuthorizationCode {
            code_hash: raw_code.sha256_hex(),
            tenant_id,
            user_id,
            client_id: consumed.client_id,
            client_name: consumed.client_name,
            redirect_uri: consumed.redirect_uri.clone(),
            code_challenge: consumed.code_challenge,
            resource: consumed.resource,
            scopes: consumed.scopes,
            created_at: now,
            expires_at: now + Duration::seconds(self.config.authorization_code_ttl_seconds),
            redeemed_at: None,
            grant_id: None,
        };

        self.oauth_repository
            .create_authorization_code(code)
            .await?;

        let redirect_uri: RedirectUri = consumed.redirect_uri.parse()?;

        let location = redirect_uri.with_query_params(
            &[
                ("code", raw_code.as_str()),
                ("iss", self.config.issuer.as_str()),
            ],
            consumed.state.as_deref(),
        );

        Ok(AuthorizationRedirect { location })
    }

    pub async fn deny_authorization(
        &self,
        transaction_id: Uuid,
        browser_binding: &str,
    ) -> Result<(), OAuthError> {
        let pending = self
            .oauth_repository
            .delete_pending_authorization(transaction_id)
            .await?
            .ok_or(OAuthError::InvalidTransaction)?;

        validate_pending(&pending, browser_binding, Utc::now())
    }

    pub async fn exchange_authorization_code(
        &self,
        request: CodeTokenRequest,
    ) -> Result<IssuedTokens, OAuthError> {
        if request.code.secret().is_empty()
            || request.client_id.as_str().is_empty()
            || request.code_verifier.is_empty()
        {
            return Err(OAuthError::InvalidRequest(
                "missing required token parameters",
            ));
        }

        let code_hash = Secret::from_raw(request.code.secret()).sha256_hex();

        let precheck = self
            .oauth_repository
            .find_authorization_code(&code_hash)
            .await?
            .ok_or(OAuthError::InvalidGrant)?;

        if precheck.redeemed_at.is_none() {
            self.load_active_account(precheck.tenant_id, precheck.user_id)
                .await?;
        }

        let now = Utc::now();
        let mut tx = self.oauth_repository.begin_transaction().await?;

        let Some(stored) = tx.find_authorization_code(&code_hash).await? else {
            let _ = tx.rollback().await;

            return Err(OAuthError::InvalidGrant);
        };

        let pkce_valid = PkceChallenge::parse(&stored.code_challenge)
            .is_ok_and(|challenge| challenge.verify(&request.code_verifier));

        if stored.client_id != request.client_id.as_str() || !pkce_valid {
            let _ = tx.rollback().await;

            return Err(OAuthError::InvalidGrant);
        }

        if let Some(redirect_uri) = request.redirect_uri.as_deref()
            && redirect_uri != stored.redirect_uri
        {
            let _ = tx.rollback().await;

            return Err(OAuthError::InvalidGrant);
        }

        if let Some(resource) = request.resource.as_deref()
            && resource
                .parse::<ResourceUri>()
                .map_or(true, |parsed| parsed.as_str() != stored.resource)
        {
            let _ = tx.rollback().await;

            return Err(OAuthError::InvalidResource);
        }

        // Code replay revokes the grant created by the first redemption.
        if stored.redeemed_at.is_some() {
            if let Some(prior_grant_id) = stored.grant_id {
                tx.revoke_grant(prior_grant_id, now).await?;
            }

            tx.commit().await?;

            return Err(OAuthError::InvalidGrant);
        }

        if stored.expires_at <= now {
            let _ = tx.rollback().await;

            return Err(OAuthError::InvalidGrant);
        }

        let grant_id = OAuthGrantId::new();
        let raw_access = Secret::generate(32);
        let raw_refresh = Secret::generate(32);

        let grant = OAuthGrant {
            id: grant_id,
            tenant_id: stored.tenant_id,
            user_id: stored.user_id,
            client_id: stored.client_id,
            client_name: stored.client_name,
            resource: stored.resource,
            scopes: stored.scopes.clone(),
            created_at: now,
            last_used_at: Some(now),
            revoked_at: None,
        };

        if let Err(error) = tx.create_grant(grant).await {
            let _ = tx.rollback().await;

            return Err(error.into());
        }

        let marked = match tx
            .mark_authorization_code_redeemed(&code_hash, now, grant_id)
            .await
        {
            Ok(marked) => marked,
            Err(error) => {
                let _ = tx.rollback().await;

                return Err(error.into());
            }
        };

        if !marked {
            let _ = tx.rollback().await;

            // A concurrent redemption won the race; revoke the grant it created.
            self.revoke_grant_for_replayed_code(&code_hash, now).await?;

            return Err(OAuthError::InvalidGrant);
        }

        let access_token = OAuthAccessToken {
            id: Uuid::new_v4(),
            grant_id,
            token_hash: raw_access.sha256_hex(),
            scopes: stored.scopes.clone(),
            created_at: now,
            expires_at: now + Duration::seconds(i64::from(self.config.access_token_ttl_seconds)),
        };

        let refresh_token = OAuthRefreshToken {
            id: Uuid::new_v4(),
            grant_id,
            token_hash: raw_refresh.sha256_hex(),
            created_at: now,
            expires_at: now + Duration::seconds(self.config.refresh_token_ttl_seconds),
            used_at: None,
        };

        if let Err(error) = tx.create_access_token(access_token).await {
            let _ = tx.rollback().await;

            return Err(error.into());
        }

        if let Err(error) = tx.create_refresh_token(refresh_token).await {
            let _ = tx.rollback().await;

            return Err(error.into());
        }

        tx.commit().await?;

        Ok(IssuedTokens {
            access_token: AccessToken::new(raw_access.into_string()),
            refresh_token: RefreshToken::new(raw_refresh.into_string()),
            expires_in_seconds: self.config.access_token_ttl_seconds,
            scopes: stored.scopes,
        })
    }

    pub async fn refresh_access_token(
        &self,
        request: RefreshTokenRequest,
    ) -> Result<IssuedTokens, OAuthError> {
        if request.refresh_token.secret().is_empty() || request.client_id.as_str().is_empty() {
            return Err(OAuthError::InvalidRequest(
                "missing required refresh parameters",
            ));
        }

        let token_hash = Secret::from_raw(request.refresh_token.secret()).sha256_hex();

        let (precheck_token, precheck_grant) = self
            .oauth_repository
            .find_refresh_token_by_hash(&token_hash)
            .await?
            .ok_or(OAuthError::InvalidGrant)?;

        if precheck_token.used_at.is_none() && precheck_grant.revoked_at.is_none() {
            self.load_active_account(precheck_grant.tenant_id, precheck_grant.user_id)
                .await?;
        }

        let now = Utc::now();
        let mut tx = self.oauth_repository.begin_transaction().await?;

        let Some((stored_token, grant)) = tx.find_refresh_token_by_hash(&token_hash).await? else {
            let _ = tx.rollback().await;

            return Err(OAuthError::InvalidGrant);
        };

        if grant.client_id != request.client_id.as_str() {
            let _ = tx.rollback().await;

            return Err(OAuthError::InvalidGrant);
        }

        if let Some(resource) = request.resource.as_deref()
            && resource
                .parse::<ResourceUri>()
                .map_or(true, |parsed| parsed.as_str() != grant.resource)
        {
            let _ = tx.rollback().await;

            return Err(OAuthError::InvalidResource);
        }

        let token_scopes =
            match ScopeSet::parse_subset(request.scope.as_deref(), &grant.scopes, &grant.scopes) {
                Ok(scopes) => scopes.into_vec(),
                Err(error) => {
                    let _ = tx.rollback().await;

                    return Err(error);
                }
            };

        if grant.revoked_at.is_some() || stored_token.expires_at <= now {
            let _ = tx.rollback().await;

            return Err(OAuthError::InvalidGrant);
        }

        let marked = match tx.mark_refresh_token_used(stored_token.id, now).await {
            Ok(marked) => marked,
            Err(error) => {
                let _ = tx.rollback().await;

                return Err(error.into());
            }
        };

        // Any reuse of an already-rotated refresh token immediately revokes the entire grant.
        if !marked {
            tx.revoke_grant(grant.id, now).await?;
            tx.commit().await?;

            return Err(OAuthError::InvalidGrant);
        }

        let raw_access = Secret::generate(32);
        let raw_next_refresh = Secret::generate(32);

        let next_refresh = OAuthRefreshToken {
            id: Uuid::new_v4(),
            grant_id: grant.id,
            token_hash: raw_next_refresh.sha256_hex(),
            created_at: now,
            expires_at: now + Duration::seconds(self.config.refresh_token_ttl_seconds),
            used_at: None,
        };

        let next_access = OAuthAccessToken {
            id: Uuid::new_v4(),
            grant_id: grant.id,
            token_hash: raw_access.sha256_hex(),
            scopes: token_scopes.clone(),
            created_at: now,
            expires_at: now + Duration::seconds(i64::from(self.config.access_token_ttl_seconds)),
        };

        if let Err(error) = tx.create_refresh_token(next_refresh).await {
            let _ = tx.rollback().await;

            return Err(error.into());
        }

        if let Err(error) = tx.create_access_token(next_access).await {
            let _ = tx.rollback().await;

            return Err(error.into());
        }

        if let Err(error) = tx.touch_grant_last_used(grant.id, now).await {
            let _ = tx.rollback().await;

            return Err(error.into());
        }

        tx.commit().await?;

        Ok(IssuedTokens {
            access_token: AccessToken::new(raw_access.into_string()),
            refresh_token: RefreshToken::new(raw_next_refresh.into_string()),
            expires_in_seconds: self.config.access_token_ttl_seconds,
            scopes: token_scopes,
        })
    }

    pub async fn revoke_token(
        &self,
        token: &str,
        client_id: Option<&str>,
    ) -> Result<(), OAuthError> {
        if token.is_empty() {
            return Err(OAuthError::InvalidRequest("token is required"));
        }

        if let Some(client_id) = client_id
            && client_id.trim().is_empty()
        {
            return Err(OAuthError::InvalidRequest("client_id must not be empty"));
        }

        let token_hash = Secret::from_raw(token).sha256_hex();
        let now = Utc::now();
        let mut tx = self.oauth_repository.begin_transaction().await?;

        let grant = if let Some((_, grant)) = tx.find_refresh_token_by_hash(&token_hash).await? {
            Some(grant)
        } else {
            tx.find_access_token_by_hash(&token_hash)
                .await?
                .map(|(_, grant)| grant)
        };

        let Some(grant) = grant else {
            let _ = tx.rollback().await;

            return Ok(());
        };

        if let Some(expected_client_id) = client_id
            && grant.client_id != expected_client_id
        {
            let _ = tx.rollback().await;

            return Ok(());
        }

        tx.revoke_grant(grant.id, now).await?;
        tx.commit().await?;

        Ok(())
    }

    pub async fn list_active_grants(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<Vec<OAuthGrant>, OAuthError> {
        Ok(self
            .oauth_repository
            .list_active_grants(tenant_id, user_id)
            .await?)
    }

    pub async fn revoke_user_grant(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        grant_id: OAuthGrantId,
    ) -> Result<bool, OAuthError> {
        Ok(self
            .oauth_repository
            .revoke_user_grant(tenant_id, user_id, grant_id, Utc::now())
            .await?)
    }

    async fn revoke_grant_for_replayed_code(
        &self,
        code_hash: &str,
        now: DateTime<Utc>,
    ) -> Result<(), OAuthError> {
        let mut tx = self.oauth_repository.begin_transaction().await?;

        if let Some(code) = tx.find_authorization_code(code_hash).await?
            && let Some(prior_grant_id) = code.grant_id
        {
            tx.revoke_grant(prior_grant_id, now).await?;
        }

        tx.commit().await?;

        Ok(())
    }

    fn resolve_resource(&self, requested: Option<&str>) -> Result<String, OAuthError> {
        let candidate = match requested {
            Some(value) if !value.trim().is_empty() => value.parse::<ResourceUri>()?,
            _ => {
                return self
                    .config
                    .allowed_resources
                    .first()
                    .cloned()
                    .ok_or(OAuthError::InvalidResource);
            }
        };

        if self
            .config
            .allowed_resources
            .iter()
            .any(|allowed| allowed == candidate.as_str())
        {
            Ok(candidate.to_string())
        } else {
            Err(OAuthError::InvalidResource)
        }
    }

    fn resolve_scopes(&self, requested: Option<&str>) -> Result<Vec<String>, OAuthError> {
        ScopeSet::parse_subset(
            requested,
            &self.config.supported_scopes,
            &self.config.default_scopes,
        )
        .map(ScopeSet::into_vec)
    }

    async fn load_active_account(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<(String, User), OAuthError> {
        let tenant = self
            .tenant_repository
            .get(tenant_id)
            .await?
            .ok_or(OAuthError::AccountUnavailable)?;

        if matches!(tenant.auth, AuthConfig::Disabled) {
            return Err(OAuthError::AccountUnavailable);
        }

        let user = self
            .user_repository
            .get(tenant_id, user_id)
            .await?
            .filter(|user| user.status == UserStatus::Active)
            .ok_or(OAuthError::AccountUnavailable)?;

        Ok((tenant.slug.into(), user))
    }

    fn redirect_error(
        &self,
        redirect_uri: &RedirectUri,
        error: &str,
        description: &str,
        state: Option<&str>,
    ) -> OAuthError {
        let location = redirect_uri.with_query_params(
            &[
                ("error", error),
                ("error_description", description),
                ("iss", self.config.issuer.as_str()),
            ],
            state,
        );

        OAuthError::AuthorizationRedirectError { location }
    }
}

fn validate_pending(
    pending: &PendingOAuthAuthorization,
    browser_binding: &str,
    now: DateTime<Utc>,
) -> Result<(), OAuthError> {
    if pending.expires_at <= now || browser_binding.is_empty() {
        return Err(OAuthError::InvalidTransaction);
    }

    let provided_hash = Secret::from_raw(browser_binding).sha256_hex();

    if verify_slices_are_equal(
        provided_hash.as_bytes(),
        pending.browser_binding_hash.as_bytes(),
    )
    .is_err()
    {
        return Err(OAuthError::InvalidTransaction);
    }

    Ok(())
}

#[cfg(test)]
mod tests;
