use std::sync::Arc;

use aws_lc_rs::{
    constant_time::verify_slices_are_equal,
    digest::{SHA256, digest},
    rand::fill,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use canopy_protocol::Scope;
use canopy_server_repositories::{
    oauth::{OAuthRepositoryError, PendingOAuthAuthorization, PendingOAuthAuthorizationRepository},
    tenant::TenantSlug,
    users::UserRole,
};
use chrono::{DateTime, Duration, Utc};
use oauth_as::{ConsentRecord, ErrorResponse};
use openidconnect::url::Url;
use uuid::Uuid;

use crate::authn::{AccountVerifier, AccountVerifierError, ActiveAccount};

use super::{
    CanopyAuthorizationRequest, CanopyOAuthSubject, ClientMetadataResolver,
    ClientMetadataResolverError, OAuthConfig, OAuthServer, OAuthServerError,
    authorization_request::RequestClient,
};

#[derive(Debug, thiserror::Error)]
pub enum OAuthConsentError {
    #[error("direct OAuth error: {0}")]
    Direct(ErrorResponse),
    #[error("authorization request failed and should redirect to client")]
    AuthorizationRedirectError { location: String },
    #[error("invalid client identifier")]
    InvalidClientId,
    #[error("failed to fetch client metadata document")]
    ClientMetadataFetchFailed,
    #[error("invalid client metadata document")]
    InvalidClientMetadata,
    #[error("invalid or expired authorization transaction")]
    InvalidTransaction,
    #[error("invalid tenant slug")]
    InvalidTenantSlug,
    #[error("authentication is required for this authorization request")]
    AuthenticationRequired,
    #[error("authenticated account belongs to a different tenant than requested")]
    TenantMismatch,
    #[error("user is inactive or tenant is disabled")]
    AccountUnavailable,
    #[error("tenant management role required for requested scopes")]
    ForbiddenScope,
    #[error("internal OAuth error: {0}")]
    Internal(#[source] anyhow::Error),
}

impl From<OAuthServerError> for OAuthConsentError {
    fn from(error: OAuthServerError) -> Self {
        match error {
            OAuthServerError::Direct(error) => Self::Direct(error),
            OAuthServerError::Redirect { location } => {
                Self::AuthorizationRedirectError { location }
            }
            OAuthServerError::Internal(error) => Self::Internal(error),
        }
    }
}

impl From<ClientMetadataResolverError> for OAuthConsentError {
    fn from(error: ClientMetadataResolverError) -> Self {
        match error {
            ClientMetadataResolverError::FetchFailed => Self::ClientMetadataFetchFailed,
            ClientMetadataResolverError::InvalidResponse => Self::InvalidClientMetadata,
        }
    }
}

impl From<OAuthRepositoryError> for OAuthConsentError {
    fn from(error: OAuthRepositoryError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<AccountVerifierError> for OAuthConsentError {
    fn from(error: AccountVerifierError) -> Self {
        Self::Internal(error.into())
    }
}

/// Pending authorization transaction created by `start_authorization`.
#[derive(Clone)]
pub struct StartedAuthorization {
    pub transaction_id: Uuid,
    pub browser_binding: String,
    pub expires_at: DateTime<Utc>,
}

impl std::fmt::Debug for StartedAuthorization {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StartedAuthorization")
            .field("transaction_id", &self.transaction_id)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// Outcome of completing OIDC authentication for a pending OAuth authorization.
#[derive(Debug)]
pub enum OAuthLoginCompletion {
    /// First-party non-admin client auto-approved and ready to redirect to the client.
    Approved(AuthorizationRedirect),
    /// Explicit consent required before issuing an authorization code.
    RequiresConsent { transaction_id: Uuid },
}

/// Consent screen details for an authenticated user reviewing a pending OAuth request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsentDetails {
    pub transaction_id: Uuid,
    pub client_id: String,
    pub client_name: String,
    pub client_host: String,
    pub redirect_host: String,
    pub redirect_is_loopback: bool,
    pub resource: String,
    pub scopes: Vec<String>,
    pub tenant_slug: String,
    pub user_display_name: String,
    pub user_email: String,
}

/// Redirect target produced after approving an OAuth consent request.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthorizationRedirect {
    pub location: String,
}

impl std::fmt::Debug for AuthorizationRedirect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthorizationRedirect")
            .finish_non_exhaustive()
    }
}

/// Host-side OAuth 2.1 consent, CIMD resolution, and grant-management service over `oauth-as`.
pub struct OAuthConsentService {
    config: OAuthConfig,
    server: Arc<dyn OAuthServer>,
    pending_repository: Arc<dyn PendingOAuthAuthorizationRepository>,
    accounts: AccountVerifier,
    client_resolver: Arc<dyn ClientMetadataResolver>,
}

impl OAuthConsentService {
    pub fn new(
        config: OAuthConfig,
        server: Arc<dyn OAuthServer>,
        pending_repository: Arc<dyn PendingOAuthAuthorizationRepository>,
        accounts: AccountVerifier,
        client_resolver: Arc<dyn ClientMetadataResolver>,
    ) -> Self {
        Self {
            config,
            server,
            pending_repository,
            accounts,
            client_resolver,
        }
    }

    #[tracing::instrument(skip_all)]
    pub async fn start_authorization(
        &self,
        request: CanopyAuthorizationRequest,
        requested_tenant: Option<TenantSlug>,
    ) -> Result<StartedAuthorization, OAuthConsentError> {
        let client_name = request
            .prepare_client(
                &self.config,
                self.client_resolver.as_ref(),
                self.server.as_ref(),
            )
            .await?;

        let validated = request.validate(&self.config, self.server.as_ref()).await?;

        let scopes: Vec<String> = validated
            .scope
            .iter()
            .map(|scope| scope.as_str().to_owned())
            .collect();

        let now = Utc::now();
        let expires_at = now + Duration::seconds(self.config.pending_authorization_ttl_seconds);
        let browser_binding = generate_secret();

        let pending = PendingOAuthAuthorization {
            id: Uuid::new_v4(),
            client_id: validated.client_id.as_str().to_owned(),
            client_name,
            redirect_uri: validated.redirect_uri,
            redirect_uri_was_explicit: validated.redirect_uri_was_explicit,
            state: validated.state,
            code_challenge: validated.code_challenge,
            resource: validated.resource.into_iter().next().unwrap_or_default(),
            scopes,
            browser_binding_hash: sha256_hex(&browser_binding),
            requested_tenant_slug: requested_tenant.map(Into::into),
            reviewed_tenant_id: None,
            reviewed_user_id: None,
            created_at: now,
            expires_at,
        };

        let created = self
            .pending_repository
            .create_pending_authorization(pending)
            .await?;

        Ok(StartedAuthorization {
            transaction_id: created.id,
            browser_binding,
            expires_at: created.expires_at,
        })
    }

    /// Consumes a pending authorization and builds an RFC 6749 error redirect to the client.
    #[tracing::instrument(skip_all, fields(%transaction_id, reason = error))]
    pub async fn fail_pending_authorization(
        &self,
        transaction_id: Uuid,
        error: &str,
    ) -> Result<AuthorizationRedirect, OAuthConsentError> {
        let consumed = self
            .pending_repository
            .delete_pending_authorization(transaction_id)
            .await?
            .ok_or(OAuthConsentError::InvalidTransaction)?;

        let location = error_redirect_location(
            &self.config.issuer,
            &consumed.redirect_uri,
            error,
            consumed.state.as_deref(),
        )?;

        Ok(AuthorizationRedirect { location })
    }

    /// Validates a pending authorization and tenant slug before starting an OIDC login for it.
    #[tracing::instrument(skip_all, level = "debug", fields(%transaction_id, tenant = %tenant_slug))]
    pub async fn validate_pending_for_login(
        &self,
        transaction_id: Uuid,
        browser_binding: &str,
        tenant_slug: &str,
    ) -> Result<TenantSlug, OAuthConsentError> {
        let pending = self
            .pending_repository
            .get_pending_authorization(transaction_id)
            .await?
            .ok_or(OAuthConsentError::InvalidTransaction)?;

        validate_pending(&pending, browser_binding, Utc::now())?;

        if pending.reviewed_tenant_id.is_some() || pending.reviewed_user_id.is_some() {
            return Err(OAuthConsentError::InvalidTransaction);
        }

        let slug = TenantSlug::try_from(tenant_slug.trim().to_owned())
            .map_err(|_| OAuthConsentError::InvalidTenantSlug)?;

        if let Some(expected) = pending.requested_tenant_slug.as_deref()
            && slug.as_ref() != expected
        {
            return Err(OAuthConsentError::TenantMismatch);
        }

        Ok(slug)
    }

    /// Completes OIDC authentication for a pending OAuth authorization transaction.
    #[tracing::instrument(
        skip_all,
        fields(%transaction_id, tenant_id = %subject.tenant_id, user_id = %subject.user_id)
    )]
    pub async fn complete_oauth_login(
        &self,
        transaction_id: Uuid,
        browser_binding: &str,
        subject: CanopyOAuthSubject,
    ) -> Result<OAuthLoginCompletion, OAuthConsentError> {
        let pending = self
            .pending_repository
            .get_pending_authorization(transaction_id)
            .await?
            .ok_or(OAuthConsentError::InvalidTransaction)?;

        validate_pending(&pending, browser_binding, Utc::now())?;

        if pending.reviewed_tenant_id.is_some() || pending.reviewed_user_id.is_some() {
            return Err(OAuthConsentError::InvalidTransaction);
        }

        let ActiveAccount { tenant, user } = self.verify_account(subject).await?;

        if let Some(expected) = pending.requested_tenant_slug.as_deref()
            && tenant.slug.as_ref() != expected
        {
            return Err(OAuthConsentError::TenantMismatch);
        }

        if RequestClient::from(pending.client_id.as_str()).auto_approves()
            && !requires_management_scope(&pending.scopes)
        {
            validate_role_for_scopes(user.role, &pending.scopes)?;

            let consumed = self
                .pending_repository
                .delete_pending_authorization(transaction_id)
                .await?
                .ok_or(OAuthConsentError::InvalidTransaction)?;

            let validated = CanopyAuthorizationRequest::from(consumed)
                .validate(&self.config, self.server.as_ref())
                .await?;

            let redirect = self.issue_approved_redirect(&validated, subject).await?;

            return Ok(OAuthLoginCompletion::Approved(redirect));
        }

        let bound = self
            .pending_repository
            .bind_pending_authorization_account(transaction_id, subject.tenant_id, subject.user_id)
            .await?;

        if !bound {
            return Err(OAuthConsentError::InvalidTransaction);
        }

        Ok(OAuthLoginCompletion::RequiresConsent { transaction_id })
    }

    #[tracing::instrument(skip_all, fields(%transaction_id))]
    pub async fn get_consent_details(
        &self,
        transaction_id: Uuid,
        browser_binding: &str,
    ) -> Result<ConsentDetails, OAuthConsentError> {
        let pending = self
            .pending_repository
            .get_pending_authorization(transaction_id)
            .await?
            .ok_or(OAuthConsentError::InvalidTransaction)?;

        validate_pending(&pending, browser_binding, Utc::now())?;

        let (Some(tenant_id), Some(user_id)) =
            (pending.reviewed_tenant_id, pending.reviewed_user_id)
        else {
            return Err(OAuthConsentError::AuthenticationRequired);
        };

        let subject = CanopyOAuthSubject::new(tenant_id, user_id);
        let ActiveAccount { tenant, user } = self.verify_account(subject).await?;

        if let Some(expected) = pending.requested_tenant_slug.as_deref()
            && tenant.slug.as_ref() != expected
        {
            return Err(OAuthConsentError::TenantMismatch);
        }

        validate_role_for_scopes(user.role, &pending.scopes)?;

        let client_host = match RequestClient::from(pending.client_id.as_str()) {
            RequestClient::FirstParty(_) => "Native application".to_owned(),
            RequestClient::Metadata(url) => host_display(url),
        };

        let (redirect_host, redirect_is_loopback) = redirect_display(&pending.redirect_uri);
        let user_email = user.email().unwrap_or_default().to_owned();

        Ok(ConsentDetails {
            transaction_id: pending.id,
            client_id: pending.client_id,
            client_name: pending.client_name,
            client_host,
            redirect_host,
            redirect_is_loopback,
            resource: pending.resource,
            scopes: pending.scopes,
            tenant_slug: tenant.slug.into(),
            user_display_name: user.display_name,
            user_email,
        })
    }

    #[tracing::instrument(skip_all, fields(%transaction_id))]
    pub async fn approve_authorization(
        &self,
        transaction_id: Uuid,
        browser_binding: &str,
    ) -> Result<AuthorizationRedirect, OAuthConsentError> {
        let pending = self
            .pending_repository
            .get_pending_authorization(transaction_id)
            .await?
            .ok_or(OAuthConsentError::InvalidTransaction)?;

        validate_pending(&pending, browser_binding, Utc::now())?;

        let (Some(tenant_id), Some(user_id)) =
            (pending.reviewed_tenant_id, pending.reviewed_user_id)
        else {
            return Err(OAuthConsentError::AuthenticationRequired);
        };

        let subject = CanopyOAuthSubject::new(tenant_id, user_id);
        let ActiveAccount { tenant, user } = self.verify_account(subject).await?;

        if let Some(expected) = pending.requested_tenant_slug.as_deref()
            && tenant.slug.as_ref() != expected
        {
            return Err(OAuthConsentError::TenantMismatch);
        }

        validate_role_for_scopes(user.role, &pending.scopes)?;

        let consumed = self
            .pending_repository
            .delete_pending_authorization(transaction_id)
            .await?
            .ok_or(OAuthConsentError::InvalidTransaction)?;

        let validated = CanopyAuthorizationRequest::from(consumed)
            .validate(&self.config, self.server.as_ref())
            .await?;

        self.issue_approved_redirect(&validated, subject).await
    }

    async fn issue_approved_redirect(
        &self,
        validated: &oauth_as::ValidatedAuthorizationRequest,
        subject: CanopyOAuthSubject,
    ) -> Result<AuthorizationRedirect, OAuthConsentError> {
        let subject_str = subject.to_string();

        self.server
            .record_consent(
                &validated.client_id,
                &subject_str,
                &validated.scope,
                &validated.resource,
            )
            .await?;

        let response = self
            .server
            .issue_authorization_code(validated, &subject_str)
            .await?;

        tracing::info!(
            tenant_id = %subject.tenant_id,
            user_id = %subject.user_id,
            client_id = %validated.client_id,
            "approved OAuth authorization"
        );

        Ok(AuthorizationRedirect {
            location: response.location(&validated.redirect_uri),
        })
    }

    #[tracing::instrument(skip_all, fields(%transaction_id))]
    pub async fn deny_authorization(
        &self,
        transaction_id: Uuid,
        browser_binding: &str,
    ) -> Result<AuthorizationRedirect, OAuthConsentError> {
        let pending = self
            .pending_repository
            .get_pending_authorization(transaction_id)
            .await?
            .ok_or(OAuthConsentError::InvalidTransaction)?;

        validate_pending(&pending, browser_binding, Utc::now())?;

        let consumed = self
            .pending_repository
            .delete_pending_authorization(transaction_id)
            .await?
            .ok_or(OAuthConsentError::InvalidTransaction)?;

        let location = error_redirect_location(
            &self.config.issuer,
            &consumed.redirect_uri,
            "access_denied",
            consumed.state.as_deref(),
        )?;

        tracing::info!(
            %transaction_id,
            client_id = %consumed.client_id,
            "denied OAuth authorization"
        );

        Ok(AuthorizationRedirect { location })
    }

    #[tracing::instrument(
        skip_all,
        level = "debug",
        fields(tenant_id = %subject.tenant_id, user_id = %subject.user_id)
    )]
    pub async fn list_active_grants(
        &self,
        subject: CanopyOAuthSubject,
    ) -> Result<Vec<Arc<ConsentRecord>>, OAuthConsentError> {
        Ok(self
            .server
            .consents_for_subject(&subject.to_string())
            .await?)
    }

    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %subject.tenant_id, user_id = %subject.user_id, %consent_id)
    )]
    pub async fn revoke_user_grant(
        &self,
        subject: CanopyOAuthSubject,
        consent_id: &str,
    ) -> Result<bool, OAuthConsentError> {
        let subject_str = subject.to_string();

        let Some(consent) = self.server.get_consent(consent_id).await? else {
            return Ok(false);
        };

        if consent.subject.as_ref() != subject_str {
            return Ok(false);
        }

        self.server.withdraw_consent(consent_id).await?;

        tracing::info!(
            tenant_id = %subject.tenant_id,
            user_id = %subject.user_id,
            %consent_id,
            "revoked OAuth grant"
        );

        Ok(true)
    }

    async fn verify_account(
        &self,
        subject: CanopyOAuthSubject,
    ) -> Result<ActiveAccount, OAuthConsentError> {
        let account = self
            .accounts
            .verify(subject.tenant_id, subject.user_id)
            .await?
            .ok_or(OAuthConsentError::AccountUnavailable)?;

        if !account.user.is_human() {
            return Err(OAuthConsentError::AccountUnavailable);
        }

        Ok(account)
    }
}

pub(super) fn error_redirect_location(
    issuer: &str,
    redirect_uri: &str,
    error: &str,
    state: Option<&str>,
) -> Result<String, OAuthConsentError> {
    let mut url = Url::parse(redirect_uri).map_err(|_| OAuthConsentError::InvalidTransaction)?;

    url.query_pairs_mut()
        .append_pair("error", error)
        .append_pair("iss", issuer);

    if let Some(state) = state {
        url.query_pairs_mut().append_pair("state", state);
    }

    Ok(url.into())
}

fn generate_secret() -> String {
    let mut bytes = [0u8; 32];
    fill(&mut bytes).expect("system CSPRNG failure");

    URL_SAFE_NO_PAD.encode(bytes)
}

fn sha256_hex(value: &str) -> String {
    hex::encode(digest(&SHA256, value.as_bytes()))
}

fn requires_management_scope(scopes: &[String]) -> bool {
    scopes.iter().any(|scope| {
        scope
            .parse::<Scope>()
            .is_ok_and(Scope::requires_management_role)
    })
}

fn validate_role_for_scopes(role: UserRole, scopes: &[String]) -> Result<(), OAuthConsentError> {
    if requires_management_scope(scopes) && !matches!(role, UserRole::Admin | UserRole::Owner) {
        return Err(OAuthConsentError::ForbiddenScope);
    }

    Ok(())
}

fn validate_pending(
    pending: &PendingOAuthAuthorization,
    browser_binding: &str,
    now: DateTime<Utc>,
) -> Result<(), OAuthConsentError> {
    if pending.expires_at <= now || browser_binding.is_empty() {
        return Err(OAuthConsentError::InvalidTransaction);
    }

    let provided_hash = sha256_hex(browser_binding);

    if verify_slices_are_equal(
        provided_hash.as_bytes(),
        pending.browser_binding_hash.as_bytes(),
    )
    .is_err()
    {
        return Err(OAuthConsentError::InvalidTransaction);
    }

    Ok(())
}

fn host_display(raw_url: &str) -> String {
    let Ok(url) = Url::parse(raw_url) else {
        return String::new();
    };

    let Some(host) = url.host_str() else {
        return String::new();
    };

    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

fn redirect_display(raw_url: &str) -> (String, bool) {
    let Ok(url) = Url::parse(raw_url) else {
        return (String::new(), false);
    };

    let is_loopback = matches!(
        url.host_str(),
        Some("127.0.0.1" | "[::1]" | "::1" | "localhost")
    );

    (host_display(raw_url), is_loopback)
}
