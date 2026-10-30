use std::sync::Arc;

use canopy_server_repositories::tenant::TenantId;
use canopy_server_repositories::users::{
    OIDCInfo, Profile, TransactionalUserRepository, User, UserRepository, UserRepositoryError,
    UserStatus,
};

#[derive(Debug, thiserror::Error)]
pub enum AuthServiceError {
    #[error("user is inactive")]
    InactiveUser,
    #[error("an explicitly verified email is required to link or provision a user")]
    UnverifiedEmail,
    #[error("just-in-time provisioning is disabled")]
    ProvisioningDisabled,
    #[error(transparent)]
    Repository(#[from] UserRepositoryError),
}

pub struct AuthService {
    user_repository: Arc<dyn TransactionalUserRepository>,
}

impl AuthService {
    pub fn new(user_repository: Arc<dyn TransactionalUserRepository>) -> Self {
        Self { user_repository }
    }

    /// Resolve claims already verified against this tenant's currently trusted OIDC configuration.
    /// Protocol validation and session issuance belong to the caller. Email linking is automatic;
    /// the provisioning flag controls only creation of a new application user.
    ///
    /// No user is returned before commit. Concurrent writes may return a repository conflict;
    /// callers can retry this operation with the same verified claims in a fresh transaction.
    pub async fn get_or_create_user(
        &self,
        tenant_id: TenantId,
        identity: OIDCInfo,
        profile: Profile,
        jit_provisioning_allowed: bool,
    ) -> Result<User, AuthServiceError> {
        let tx = self.user_repository.begin_transaction(tenant_id).await?;
        let result = Self::resolve_user(
            tx.as_ref(),
            tenant_id,
            identity,
            profile,
            jit_provisioning_allowed,
        )
        .await;
        match result {
            Ok(user) => {
                tx.commit().await?;
                Ok(user)
            }
            Err(error) => {
                if let Err(cancel_error) = tx.cancel().await {
                    tracing::warn!(%cancel_error, "failed to cancel user resolution");
                }
                Err(error)
            }
        }
    }

    async fn resolve_user(
        repository: &dyn UserRepository,
        tenant_id: TenantId,
        identity: OIDCInfo,
        mut profile: Profile,
        jit_provisioning_allowed: bool,
    ) -> Result<User, AuthServiceError> {
        if let Some(user) = repository.find_by_identity(tenant_id, &identity).await? {
            Self::require_active(&user)?;
            // The external identity remains authoritative even when its new email is occupied.
            if let Some(owner) = repository.find_by_email(tenant_id, &profile.email).await?
                && owner.id != user.id
            {
                tracing::warn!(%tenant_id, user_id = %user.id, conflicting_user_id = %owner.id,
                    "OIDC email is already in use; keeping the user's cached email");
                profile.email = user.profile.email.clone();
                profile.email_verified = user.profile.email_verified;
            }
            return Self::sync_profile(repository, tenant_id, user, profile).await;
        }

        if !profile.email_verified {
            return Err(AuthServiceError::UnverifiedEmail);
        }
        if let Some(user) = repository.find_by_email(tenant_id, &profile.email).await? {
            Self::require_active(&user)?;
            // A conflict must fail login rather than falling through to provisioning.
            repository
                .create_identity(tenant_id, user.id, identity)
                .await?;
            return Self::sync_profile(repository, tenant_id, user, profile).await;
        }
        if !jit_provisioning_allowed {
            return Err(AuthServiceError::ProvisioningDisabled);
        }
        let user = repository.create(tenant_id, profile).await?;
        repository
            .create_identity(tenant_id, user.id, identity)
            .await?;
        // Identity creation advances the user's revision; return the final stored version.
        Ok(repository
            .get(tenant_id, user.id)
            .await?
            .ok_or(UserRepositoryError::NotFound)?)
    }

    fn require_active(user: &User) -> Result<(), AuthServiceError> {
        match user.status {
            UserStatus::Active => Ok(()),
            UserStatus::Inactive => Err(AuthServiceError::InactiveUser),
        }
    }

    async fn sync_profile(
        repository: &dyn UserRepository,
        tenant_id: TenantId,
        user: User,
        mut profile: Profile,
    ) -> Result<User, AuthServiceError> {
        if profile.avatar_url.is_none() {
            profile.avatar_url = user.profile.avatar_url;
        }
        // Always write the selected user so concurrent deactivation or identity changes conflict.
        Ok(repository
            .update_profile(tenant_id, user.id, profile)
            .await?)
    }
}
