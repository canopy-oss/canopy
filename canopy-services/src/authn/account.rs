use std::sync::Arc;

use canopy_server_repositories::{
    tenant::{AuthConfig, Tenant, TenantId, TenantRepository, TenantRepositoryError},
    users::{User, UserId, UserRepository, UserRepositoryError, UserStatus},
};

#[cfg(test)]
mod tests;

/// Verified tenant and active user pair.
#[derive(Clone, Debug)]
pub struct ActiveAccount {
    pub tenant: Tenant,
    pub user: User,
}

#[derive(Debug, thiserror::Error)]
pub enum AccountVerifierError {
    #[error(transparent)]
    TenantRepository(#[from] TenantRepositoryError),
    #[error(transparent)]
    UserRepository(#[from] UserRepositoryError),
}

/// Verifies that a tenant has authentication enabled and a user is active.
#[derive(Clone)]
pub struct AccountVerifier {
    user_repository: Arc<dyn UserRepository>,
    tenant_repository: Arc<dyn TenantRepository>,
}

impl AccountVerifier {
    pub fn new(
        user_repository: Arc<dyn UserRepository>,
        tenant_repository: Arc<dyn TenantRepository>,
    ) -> Self {
        Self {
            user_repository,
            tenant_repository,
        }
    }

    #[tracing::instrument(skip_all, level = "debug", fields(%tenant_id, %user_id))]
    pub async fn verify(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<Option<ActiveAccount>, AccountVerifierError> {
        let Some(tenant) = self.tenant_repository.get(tenant_id).await? else {
            return Ok(None);
        };

        if matches!(tenant.auth, AuthConfig::Disabled) {
            return Ok(None);
        }

        let Some(user) = self
            .user_repository
            .get(tenant_id, user_id)
            .await?
            .filter(|user| user.status == UserStatus::Active)
        else {
            return Ok(None);
        };

        Ok(Some(ActiveAccount { tenant, user }))
    }
}
