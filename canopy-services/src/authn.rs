use std::{collections::BTreeSet, sync::Arc};

use async_trait::async_trait;
use canopy_protocol::{AcpSessionId, ApiTokenId, Scope, WebhookId};
use canopy_server_repositories::pending_login::{
    PendingLoginRepository, PendingLoginRepositoryError,
};
use canopy_server_repositories::tenant::{TenantId, TenantRepository, TenantRepositoryError};
use canopy_server_repositories::users::{
    HumanDetails, NewUser, OIDCInfo, User, UserDetails, UserDetailsPatch, UserId, UserPatch,
    UserRepository, UserRepositoryError, UserRepositoryTransaction, UserRole, UserStatus,
};
use chrono::{DateTime, Utc};

use crate::object_storage::ObjectStorage;

mod account;
pub mod bearer;
mod callback;
mod discovery;
mod login;
pub mod oauth;
pub mod passkey;
mod session;
pub mod tasks;

#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;

pub use account::{AccountVerifier, AccountVerifierError, ActiveAccount};
pub use bearer::{API_TOKEN_PREFIX, BearerAuthError, BearerAuthService};
pub use callback::{
    CallbackOutcome, LoginCallback, LoginSession, OAuthLoginResult, valid_login_secret,
    valid_return_path,
};
#[cfg(any(test, feature = "mock"))]
pub use discovery::MockOidcProviderCache;
pub use discovery::{
    MokaOidcProviderCache, MokaOidcProviderCacheConfig, OidcProviderCache, OidcProviderMetadata,
    PkceProviderMetadata,
};
pub use login::TenantLogin;
pub use passkey::{
    IssuedPasskeySetupLink, MokaPasskeyChallengeStore, PasskeyChallengeStore, PasskeyLoginInfo,
    PasskeyLoginTicket, PasskeyRegistrationSession, PasskeyRegistrationStart, PasskeyService,
    PasskeyServiceError, PasskeySetupInfo,
};
pub use session::{SessionConfig, SessionService, session_hash};

#[derive(Clone, Debug)]
pub struct AuthenticatedPrincipal {
    pub tenant_id: TenantId,
    pub user_id: canopy_server_repositories::users::UserId,
    pub authentication: AuthenticationContext,
}

#[derive(Clone, Debug)]
pub enum AuthenticationContext {
    Session {
        session_id: uuid::Uuid,
    },
    OAuth {
        client_id: oauth::ClientId,
        scopes: oauth::ScopeSet,
        family_id: Option<String>,
        token_id: String,
    },
    ApiToken {
        token_id: ApiTokenId,
        scopes: BTreeSet<Scope>,
        acp_session_id: Option<AcpSessionId>,
    },
    Webhook {
        webhook_id: WebhookId,
    },
}

impl AuthenticationContext {
    /// Returns a static label identifying the authentication mechanism.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Session { .. } => "session",
            Self::OAuth { .. } => "oauth",
            Self::ApiToken { .. } => "api_token",
            Self::Webhook { .. } => "webhook",
        }
    }
}

impl AuthenticatedPrincipal {
    pub fn session(
        tenant_id: TenantId,
        user_id: canopy_server_repositories::users::UserId,
        session_id: uuid::Uuid,
    ) -> Self {
        Self {
            tenant_id,
            user_id,
            authentication: AuthenticationContext::Session { session_id },
        }
    }

    pub fn webhook(
        tenant_id: TenantId,
        user_id: canopy_server_repositories::users::UserId,
        webhook_id: WebhookId,
    ) -> Self {
        Self {
            tenant_id,
            user_id,
            authentication: AuthenticationContext::Webhook { webhook_id },
        }
    }

    /// Returns whether the credential used by this principal grants `scope`.
    pub fn has_scope(&self, scope: Scope) -> bool {
        match &self.authentication {
            AuthenticationContext::Session { .. } => true,
            AuthenticationContext::OAuth { scopes, .. } => scopes.contains(scope.as_str()),
            AuthenticationContext::ApiToken { scopes, .. } => scopes.contains(&scope),
            AuthenticationContext::Webhook { .. } => false,
        }
    }

    /// Returns the bound ACP session ID when authenticated with a session-scoped agent API token.
    pub fn acp_session_id(&self) -> Option<AcpSessionId> {
        match &self.authentication {
            AuthenticationContext::ApiToken { acp_session_id, .. } => *acp_session_id,
            AuthenticationContext::Session { .. }
            | AuthenticationContext::OAuth { .. }
            | AuthenticationContext::Webhook { .. } => None,
        }
    }
}

impl From<oauth::AuthenticatedOAuthPrincipal> for AuthenticatedPrincipal {
    fn from(value: oauth::AuthenticatedOAuthPrincipal) -> Self {
        Self {
            tenant_id: value.subject.tenant_id,
            user_id: value.subject.user_id,
            authentication: AuthenticationContext::OAuth {
                client_id: value.client_id,
                scopes: value.scopes,
                family_id: value.family_id,
                token_id: value.token_id,
            },
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AuthenticationServiceError {
    #[error(transparent)]
    Grants(#[from] oauth::OAuthConsentError),
    #[error("invalid tenant slug")]
    InvalidTenantSlug,
    #[error("tenant was not found")]
    TenantNotFound,
    #[error("tenant authentication is disabled")]
    TenantDisabled,
    #[error("invalid tenant OIDC configuration")]
    InvalidOidcConfiguration,
    #[error("OIDC provider discovery failed")]
    ProviderDiscovery,
    #[error("OIDC provider does not support the required authorization code flow")]
    UnsupportedProvider,
    #[error("invalid or expired login transaction")]
    InvalidLoginTransaction,
    #[error("identity provider declined authorization")]
    AuthorizationDenied,
    #[error("invalid authorization response")]
    InvalidAuthorizationResponse,
    #[error("identity provider token request failed")]
    ProviderTokenRequest,
    #[error("invalid identity token or required claims")]
    InvalidIdentityToken,
    #[error("invalid session token configuration")]
    InvalidSessionConfiguration,
    #[error(transparent)]
    SessionRepository(#[from] canopy_server_repositories::session::SessionRepositoryError),
    #[error("invalid or expired session token")]
    InvalidSessionToken,
    #[error("user is inactive")]
    InactiveUser,
    #[error("an explicitly verified email is required to link or provision a user")]
    UnverifiedEmail,
    #[error(transparent)]
    Repository(#[from] UserRepositoryError),
    #[error(transparent)]
    TenantRepository(#[from] TenantRepositoryError),
    #[error(transparent)]
    PendingLoginRepository(#[from] PendingLoginRepositoryError),
    #[error(transparent)]
    Passkey(#[from] PasskeyServiceError),
}

impl From<AccountVerifierError> for AuthenticationServiceError {
    fn from(error: AccountVerifierError) -> Self {
        match error {
            AccountVerifierError::TenantRepository(error) => Self::TenantRepository(error),
            AccountVerifierError::UserRepository(error) => Self::Repository(error),
        }
    }
}

/// Issues persisted user sessions after identity verification.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait SessionIssuer: Send + Sync {
    async fn issue(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        identity_provider_issuer: String,
        authenticated_at: DateTime<Utc>,
    ) -> Result<(String, DateTime<Utc>), AuthenticationServiceError>;
}

/// Starts a passkey sign-in transaction for a passkey-enabled tenant.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait PasskeyLoginStarter: Send + Sync {
    async fn start_login(
        &self,
        tenant_id: TenantId,
        tenant_slug: canopy_server_repositories::tenant::TenantSlug,
        return_path: Option<String>,
        oauth_transaction_id: Option<uuid::Uuid>,
    ) -> Result<TenantLogin, PasskeyServiceError>;
}

/// Configuration for [`AuthenticationService`].
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuthenticationServiceConfig {
    /// Local-development opt-in permitting literal loopback hosts over HTTP.
    pub allow_insecure_loopback: bool,
}

pub struct AuthenticationService {
    user_repository: Arc<dyn UserRepository>,
    tenant_repository: Arc<dyn TenantRepository>,
    pending_login_repository: Arc<dyn PendingLoginRepository>,
    session_issuer: Arc<dyn SessionIssuer>,
    profile_storage: Arc<dyn ObjectStorage>,
    provider_cache: Arc<dyn OidcProviderCache>,
    passkey_login: Arc<dyn PasskeyLoginStarter>,
    config: AuthenticationServiceConfig,
}

impl AuthenticationService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        user_repository: Arc<dyn UserRepository>,
        tenant_repository: Arc<dyn TenantRepository>,
        pending_login_repository: Arc<dyn PendingLoginRepository>,
        session_issuer: Arc<dyn SessionIssuer>,
        profile_storage: Arc<dyn ObjectStorage>,
        provider_cache: Arc<dyn OidcProviderCache>,
        passkey_login: Arc<dyn PasskeyLoginStarter>,
        config: AuthenticationServiceConfig,
    ) -> Self {
        Self {
            user_repository,
            tenant_repository,
            pending_login_repository,
            session_issuer,
            profile_storage,
            provider_cache,
            passkey_login,
            config,
        }
    }

    /// Resolve claims already verified against this tenant's currently trusted OIDC configuration.
    /// Protocol validation and session issuance belong to the caller. New identities require an
    /// explicitly verified email to link an existing user or provision a new one.
    ///
    /// No user is returned before commit. Concurrent writes may return a repository conflict;
    /// callers can retry this operation with the same verified claims in a fresh transaction.
    #[tracing::instrument(skip_all, fields(%tenant_id))]
    pub async fn get_or_create_user(
        &self,
        tenant_id: TenantId,
        identity: OIDCInfo,
        display_name: String,
        details: HumanDetails,
    ) -> Result<User, AuthenticationServiceError> {
        let mut tx = self.user_repository.begin_transaction(tenant_id).await?;

        let result =
            Self::resolve_user(tx.as_mut(), tenant_id, identity, display_name, details).await;

        match result {
            Ok(user) => {
                tx.commit().await?;

                Ok(user)
            }
            Err(error) => {
                if let Err(rollback_error) = tx.rollback().await {
                    tracing::warn!(%rollback_error, "failed to roll back user resolution");
                }

                Err(error)
            }
        }
    }

    async fn resolve_user(
        repository: &mut dyn UserRepositoryTransaction,
        tenant_id: TenantId,
        identity: OIDCInfo,
        display_name: String,
        mut details: HumanDetails,
    ) -> Result<User, AuthenticationServiceError> {
        if let Some(user) = repository.find_by_identity(&identity).await? {
            Self::require_active(&user)?;

            // The external identity remains authoritative even when its new email is occupied.
            if let Some(owner) = repository.find_by_email(&details.email).await?
                && owner.id != user.id
            {
                tracing::warn!(%tenant_id, user_id = %user.id, conflicting_user_id = %owner.id,
                    "OIDC email is already in use; keeping the user's cached email");

                if let UserDetails::Human(existing) = &user.details {
                    details.email = existing.email.clone();
                    details.email_verified = existing.email_verified;
                }
            }

            return Self::sync_profile(repository, user, display_name, details).await;
        }

        if !details.email_verified {
            return Err(AuthenticationServiceError::UnverifiedEmail);
        }

        if let Some(user) = repository.find_by_email(&details.email).await? {
            Self::require_active(&user)?;

            // A conflict must fail login rather than falling through to provisioning.
            repository.create_identity(user.id, identity).await?;

            return Self::sync_profile(repository, user, display_name, details).await;
        }

        let user = repository
            .create(NewUser {
                display_name,
                role: UserRole::Member,
                details: UserDetails::Human(details),
            })
            .await?;

        repository.create_identity(user.id, identity).await?;

        // Identity creation advances the user's revision; return the final stored version.
        Ok(repository
            .get(user.id)
            .await?
            .ok_or(UserRepositoryError::NotFound)?)
    }

    fn require_active(user: &User) -> Result<(), AuthenticationServiceError> {
        if !user.is_human() {
            return Err(AuthenticationServiceError::InactiveUser);
        }

        match user.status {
            UserStatus::Active => Ok(()),
            UserStatus::Inactive => Err(AuthenticationServiceError::InactiveUser),
        }
    }

    async fn sync_profile(
        repository: &mut dyn UserRepositoryTransaction,
        user: User,
        display_name: String,
        details: HumanDetails,
    ) -> Result<User, AuthenticationServiceError> {
        // Always write the selected user so concurrent deactivation or identity changes conflict.
        Ok(repository
            .update(
                user.id,
                UserPatch {
                    display_name: Some(display_name),
                    details: Some(UserDetailsPatch::Human(details)),
                    ..Default::default()
                },
            )
            .await?)
    }
}
