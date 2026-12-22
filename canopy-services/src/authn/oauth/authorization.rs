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
    #[error("signed-in session changed while reviewing consent")]
    SessionChanged,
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

/// Outcome of starting an OAuth authorization request.
#[derive(Debug)]
pub enum AuthorizationStart {
    /// First-party client auto-approved for an already signed-in user.
    Approved(AuthorizationRedirect),
    /// Pending authorization awaiting login and/or explicit user consent.
    Pending(StartedAuthorization),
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
    pub redirect_url: Option<String>,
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

    pub async fn start_authorization(
        &self,
        request: CanopyAuthorizationRequest,
        subject: Option<CanopyOAuthSubject>,
    ) -> Result<AuthorizationStart, OAuthConsentError> {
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

        if RequestClient::from(validated.client_id.as_str()).auto_approves()
            && let Some(subject) = subject
        {
            let ActiveAccount { user, .. } = self.verify_account(subject).await?;

            validate_role_for_scopes(user.role, &scopes)?;

            let redirect = self.issue_approved_redirect(&validated, subject).await?;

            return Ok(AuthorizationStart::Approved(redirect));
        }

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
            reviewed_tenant_id: None,
            reviewed_user_id: None,
            reviewed_session_id: None,
            created_at: now,
            expires_at,
        };

        let created = self
            .pending_repository
            .create_pending_authorization(pending)
            .await?;

        Ok(AuthorizationStart::Pending(StartedAuthorization {
            transaction_id: created.id,
            browser_binding,
            expires_at: created.expires_at,
        }))
    }

    pub async fn get_consent_details(
        &self,
        transaction_id: Uuid,
        browser_binding: &str,
        subject: CanopyOAuthSubject,
        session_id: Uuid,
    ) -> Result<ConsentDetails, OAuthConsentError> {
        let pending = self
            .pending_repository
            .get_pending_authorization(transaction_id)
            .await?
            .ok_or(OAuthConsentError::InvalidTransaction)?;

        validate_pending(&pending, browser_binding, Utc::now())?;

        let ActiveAccount { tenant, user } = self.verify_account(subject).await?;

        validate_role_for_scopes(user.role, &pending.scopes)?;

        let client_host = match RequestClient::from(pending.client_id.as_str()) {
            RequestClient::FirstParty(_) => "Native application".to_owned(),
            RequestClient::Metadata(url) => host_display(url),
        };

        let (redirect_host, redirect_is_loopback) = redirect_display(&pending.redirect_uri);
        let user_email = user.email().unwrap_or_default().to_owned();

        if RequestClient::from(pending.client_id.as_str()).auto_approves() {
            let consumed = self
                .pending_repository
                .delete_pending_authorization(transaction_id)
                .await?
                .ok_or(OAuthConsentError::InvalidTransaction)?;

            let client_id = consumed.client_id.clone();
            let client_name = consumed.client_name.clone();
            let resource = consumed.resource.clone();
            let scopes = consumed.scopes.clone();

            let validated = CanopyAuthorizationRequest::from(consumed)
                .validate(&self.config, self.server.as_ref())
                .await?;

            let redirect = self.issue_approved_redirect(&validated, subject).await?;

            return Ok(ConsentDetails {
                transaction_id,
                client_id,
                client_name,
                client_host,
                redirect_host,
                redirect_is_loopback,
                resource,
                scopes,
                tenant_slug: tenant.slug.into(),
                user_display_name: user.display_name,
                user_email,
                redirect_url: Some(redirect.location),
            });
        }

        self.pending_repository
            .bind_pending_authorization_account(
                transaction_id,
                subject.tenant_id,
                subject.user_id,
                session_id,
            )
            .await?;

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
            redirect_url: None,
        })
    }

    pub async fn approve_authorization(
        &self,
        transaction_id: Uuid,
        browser_binding: &str,
        subject: CanopyOAuthSubject,
        session_id: Uuid,
    ) -> Result<AuthorizationRedirect, OAuthConsentError> {
        let pending = self
            .pending_repository
            .get_pending_authorization(transaction_id)
            .await?
            .ok_or(OAuthConsentError::InvalidTransaction)?;

        validate_pending(&pending, browser_binding, Utc::now())?;

        let matches_reviewed = pending.reviewed_tenant_id == Some(subject.tenant_id)
            && pending.reviewed_user_id == Some(subject.user_id)
            && pending.reviewed_session_id == Some(session_id);

        if !matches_reviewed {
            return Err(OAuthConsentError::SessionChanged);
        }

        let consumed = self
            .pending_repository
            .delete_pending_authorization(transaction_id)
            .await?
            .ok_or(OAuthConsentError::InvalidTransaction)?;

        let ActiveAccount { user, .. } = self.verify_account(subject).await?;

        validate_role_for_scopes(user.role, &consumed.scopes)?;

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

        Ok(AuthorizationRedirect {
            location: response.location(&validated.redirect_uri),
        })
    }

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

        Ok(AuthorizationRedirect { location })
    }

    pub async fn list_active_grants(
        &self,
        subject: CanopyOAuthSubject,
    ) -> Result<Vec<Arc<ConsentRecord>>, OAuthConsentError> {
        Ok(self
            .server
            .consents_for_subject(&subject.to_string())
            .await?)
    }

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

fn validate_role_for_scopes(role: UserRole, scopes: &[String]) -> Result<(), OAuthConsentError> {
    let requires_manager = scopes.iter().any(|scope| {
        scope
            .parse::<Scope>()
            .is_ok_and(Scope::requires_management_role)
    });

    if requires_manager && !matches!(role, UserRole::Admin | UserRole::Owner) {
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
