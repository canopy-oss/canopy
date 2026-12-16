use std::{collections::BTreeSet, sync::Arc};

use canopy_protocol::{ApiTokenId, Scope};
use canopy_server_repositories::pending_login::{
    PendingLoginRepository, PendingLoginRepositoryError,
};
use canopy_server_repositories::tenant::{TenantId, TenantRepository, TenantRepositoryError};
use canopy_server_repositories::users::{
    NewUser, OIDCInfo, Profile, User, UserKind, UserRepository, UserRepositoryError,
    UserRepositoryTransaction, UserStatus,
};

mod account;
pub mod bearer;
mod callback;
mod login;
pub mod oauth;
mod session;

#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;

pub use account::{AccountVerifier, AccountVerifierError, ActiveAccount};
pub use bearer::{
    API_TOKEN_PREFIX, BearerAuthError, BearerAuthService, api_token_hash, is_api_token,
};
pub use callback::{LoginCallback, LoginSession, valid_login_secret, valid_return_path};
pub use login::TenantLogin;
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
    },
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

    /// Returns whether the credential used by this principal grants `scope`.
    pub fn has_scope(&self, scope: Scope) -> bool {
        match &self.authentication {
            AuthenticationContext::Session { .. } => true,
            AuthenticationContext::OAuth { scopes, .. } => scopes.contains(scope.as_str()),
            AuthenticationContext::ApiToken { scopes, .. } => scopes.contains(&scope),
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
}

impl From<AccountVerifierError> for AuthenticationServiceError {
    fn from(error: AccountVerifierError) -> Self {
        match error {
            AccountVerifierError::TenantRepository(error) => Self::TenantRepository(error),
            AccountVerifierError::UserRepository(error) => Self::Repository(error),
        }
    }
}

pub struct AuthenticationService {
    user_repository: Arc<dyn UserRepository>,
    tenant_repository: Arc<dyn TenantRepository>,
    pending_login_repository: Arc<dyn PendingLoginRepository>,
    session_tokens: Arc<SessionService>,
    allow_insecure_loopback: bool,
}

impl AuthenticationService {
    pub fn new(
        user_repository: Arc<dyn UserRepository>,
        tenant_repository: Arc<dyn TenantRepository>,
        pending_login_repository: Arc<dyn PendingLoginRepository>,
        session_tokens: Arc<SessionService>,
    ) -> Self {
        Self {
            user_repository,
            tenant_repository,
            pending_login_repository,
            session_tokens,
            allow_insecure_loopback: false,
        }
    }

    /// Explicit local-development opt-in. Only literal loopback hosts may use HTTP.
    pub fn with_insecure_loopback_for_development(mut self) -> Self {
        self.allow_insecure_loopback = true;
        self
    }

    /// Resolve claims already verified against this tenant's currently trusted OIDC configuration.
    /// Protocol validation and session issuance belong to the caller. New identities require an
    /// explicitly verified email to link an existing user or provision a new one.
    ///
    /// No user is returned before commit. Concurrent writes may return a repository conflict;
    /// callers can retry this operation with the same verified claims in a fresh transaction.
    pub async fn get_or_create_user(
        &self,
        tenant_id: TenantId,
        identity: OIDCInfo,
        profile: Profile,
    ) -> Result<User, AuthenticationServiceError> {
        let mut tx = self.user_repository.begin_transaction(tenant_id).await?;

        let result = Self::resolve_user(tx.as_mut(), tenant_id, identity, profile).await;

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
        mut profile: Profile,
    ) -> Result<User, AuthenticationServiceError> {
        if let Some(user) = repository.find_by_identity(&identity).await? {
            Self::require_active(&user)?;

            // The external identity remains authoritative even when its new email is occupied.
            if let Some(owner) = repository.find_by_email(&profile.email).await?
                && owner.id != user.id
            {
                tracing::warn!(%tenant_id, user_id = %user.id, conflicting_user_id = %owner.id,
                    "OIDC email is already in use; keeping the user's cached email");

                profile.email = user.profile.email.clone();
                profile.email_verified = user.profile.email_verified;
            }

            return Self::sync_profile(repository, user, profile).await;
        }

        if !profile.email_verified {
            return Err(AuthenticationServiceError::UnverifiedEmail);
        }

        if let Some(user) = repository.find_by_email(&profile.email).await? {
            Self::require_active(&user)?;

            // A conflict must fail login rather than falling through to provisioning.
            repository.create_identity(user.id, identity).await?;

            return Self::sync_profile(repository, user, profile).await;
        }

        let user = repository.create(NewUser::Human(profile)).await?;

        repository.create_identity(user.id, identity).await?;

        // Identity creation advances the user's revision; return the final stored version.
        Ok(repository
            .get(user.id)
            .await?
            .ok_or(UserRepositoryError::NotFound)?)
    }

    fn require_active(user: &User) -> Result<(), AuthenticationServiceError> {
        if user.kind != UserKind::Human {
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
        mut profile: Profile,
    ) -> Result<User, AuthenticationServiceError> {
        if profile.avatar_url.is_none() {
            profile.avatar_url = user.profile.avatar_url;
        }

        // Always write the selected user so concurrent deactivation or identity changes conflict.
        Ok(repository.update_profile(user.id, profile).await?)
    }
}
