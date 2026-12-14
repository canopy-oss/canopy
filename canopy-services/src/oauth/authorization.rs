use std::{borrow::Cow, sync::Arc};

use aws_lc_rs::{
    constant_time::verify_slices_are_equal,
    digest::{SHA256, digest},
    rand::fill,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use canopy_server_repositories::{
    oauth::{OAuthRepositoryError, PendingOAuthAuthorization, PendingOAuthAuthorizationRepository},
    tenant::{AuthConfig, TenantRepository, TenantRepositoryError},
    users::{User, UserRepository, UserRepositoryError, UserStatus},
};
use chrono::{DateTime, Duration, Utc};
use oauth_as::{
    AuthorizationRequest, ClientIdUrl, ConsentRecord, ErrorResponse, ScopeSet,
    ValidatedClientIdDocument,
};
use openidconnect::url::Url;
use uuid::Uuid;

use super::{
    CanopyOAuthSubject, ClientMetadataResolver, ClientMetadataResolverError, OAuthConfig,
    OAuthServer, OAuthServerError,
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

impl From<UserRepositoryError> for OAuthConsentError {
    fn from(error: UserRepositoryError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<TenantRepositoryError> for OAuthConsentError {
    fn from(error: TenantRepositoryError) -> Self {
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
    user_repository: Arc<dyn UserRepository>,
    tenant_repository: Arc<dyn TenantRepository>,
    client_resolver: Arc<dyn ClientMetadataResolver>,
}

impl OAuthConsentService {
    pub fn new(
        config: OAuthConfig,
        server: Arc<dyn OAuthServer>,
        pending_repository: Arc<dyn PendingOAuthAuthorizationRepository>,
        user_repository: Arc<dyn UserRepository>,
        tenant_repository: Arc<dyn TenantRepository>,
        client_resolver: Arc<dyn ClientMetadataResolver>,
    ) -> Self {
        Self {
            config,
            server,
            pending_repository,
            user_repository,
            tenant_repository,
            client_resolver,
        }
    }

    pub async fn start_authorization(
        &self,
        mut request: AuthorizationRequest<'static>,
    ) -> Result<StartedAuthorization, OAuthConsentError> {
        let client_id = request
            .client_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .ok_or(OAuthConsentError::InvalidClientId)?;

        let cimd_policy = self.config.cimd_policy();

        let client_id_url = ClientIdUrl::parse(client_id, &cimd_policy)
            .map_err(|_| OAuthConsentError::InvalidClientId)?;

        let document_bytes = self
            .client_resolver
            .fetch(&client_id_url, cimd_policy.max_document_bytes)
            .await?;

        let validated_doc =
            ValidatedClientIdDocument::validate(&client_id_url, &document_bytes, &cimd_policy)
                .map_err(|_| OAuthConsentError::InvalidClientMetadata)?;

        let mut client = validated_doc.to_client();

        if client.default_scopes.is_empty()
            && let Ok(defaults) = ScopeSet::parse(&self.config.default_scopes.join(" "))
        {
            client.default_scopes = defaults;
        }

        let client_name = client
            .name
            .clone()
            .unwrap_or_else(|| client.client_id.as_str().to_owned());

        self.server.register_client(client).await?;

        if request.resource.is_empty()
            && let Some(default_resource) = self.config.default_resource()
        {
            request
                .resource
                .push(Cow::Owned(default_resource.to_owned()));
        }

        let validated = self.server.validate_authorization_request(request).await?;

        let now = Utc::now();
        let expires_at = now + Duration::seconds(self.config.pending_authorization_ttl_seconds);
        let browser_binding = generate_secret();

        let _ = self
            .pending_repository
            .delete_expired_pending_authorizations(now)
            .await;

        let scopes = validated
            .scope
            .iter()
            .map(|scope| scope.as_str().to_owned())
            .collect();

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

        Ok(StartedAuthorization {
            transaction_id: created.id,
            browser_binding,
            expires_at: created.expires_at,
        })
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

        let (tenant_slug, user) = self.load_active_account(subject).await?;

        self.pending_repository
            .bind_pending_authorization_account(
                transaction_id,
                subject.tenant_id,
                subject.user_id,
                session_id,
            )
            .await?;

        let client_host = host_display(&pending.client_id);
        let (redirect_host, redirect_is_loopback) = redirect_display(&pending.redirect_uri);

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

        self.load_active_account(subject).await?;

        let scope_str = consumed.scopes.join(" ");

        let mut oauth_req = AuthorizationRequest::default();
        oauth_req.response_type = Some(Cow::Borrowed("code"));
        oauth_req.client_id = Some(Cow::Owned(consumed.client_id));

        if consumed.redirect_uri_was_explicit {
            oauth_req.redirect_uri = Some(Cow::Owned(consumed.redirect_uri));
        }

        oauth_req.scope = Some(Cow::Owned(scope_str));
        oauth_req.state = consumed.state.map(Cow::Owned);
        oauth_req.code_challenge = Some(Cow::Owned(consumed.code_challenge));
        oauth_req.code_challenge_method = Some(Cow::Borrowed("S256"));

        if !consumed.resource.is_empty() {
            oauth_req.resource = vec![Cow::Owned(consumed.resource)];
        }

        let validated = self
            .server
            .validate_authorization_request(oauth_req)
            .await?;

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
            .issue_authorization_code(&validated, &subject_str)
            .await?;

        Ok(AuthorizationRedirect {
            location: response.location(&validated.redirect_uri),
        })
    }

    pub async fn deny_authorization(
        &self,
        transaction_id: Uuid,
        browser_binding: &str,
    ) -> Result<(), OAuthConsentError> {
        let pending = self
            .pending_repository
            .delete_pending_authorization(transaction_id)
            .await?
            .ok_or(OAuthConsentError::InvalidTransaction)?;

        validate_pending(&pending, browser_binding, Utc::now())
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

    async fn load_active_account(
        &self,
        subject: CanopyOAuthSubject,
    ) -> Result<(String, User), OAuthConsentError> {
        let tenant = self
            .tenant_repository
            .get(subject.tenant_id)
            .await?
            .ok_or(OAuthConsentError::AccountUnavailable)?;

        if matches!(tenant.auth, AuthConfig::Disabled) {
            return Err(OAuthConsentError::AccountUnavailable);
        }

        let user = self
            .user_repository
            .get(subject.tenant_id, subject.user_id)
            .await?
            .filter(|user| user.status == UserStatus::Active)
            .ok_or(OAuthConsentError::AccountUnavailable)?;

        Ok((tenant.slug.into(), user))
    }
}

fn generate_secret() -> String {
    let mut bytes = [0u8; 32];
    fill(&mut bytes).expect("system CSPRNG failure");

    URL_SAFE_NO_PAD.encode(bytes)
}

fn sha256_hex(value: &str) -> String {
    hex::encode(digest(&SHA256, value.as_bytes()))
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
