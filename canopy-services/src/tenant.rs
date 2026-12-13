use std::sync::Arc;

use canopy_server_repositories::{
    tenant::{Tenant, TenantRepository, TenantRepositoryError},
    users::{UserId, UserRole},
};

pub use canopy_server_repositories::tenant::{
    GroupId, NewUserGroup, TenantId, TenantSlug, UserGroup,
};

use crate::authz::{AccessRequirement, AuthorizationError, AuthorizationService};

const MANAGEMENT_ROLES: &[UserRole] = &[UserRole::Owner, UserRole::Admin];

#[derive(Debug, thiserror::Error)]
pub enum TenantServiceError {
    #[error("tenant management role required")]
    Forbidden,
    #[error("tenant, group, or member not found")]
    NotFound,
    #[error("tenant update conflicted")]
    Conflict,
    #[error("internal error: {0}")]
    Internal(#[source] anyhow::Error),
}

impl From<TenantRepositoryError> for TenantServiceError {
    fn from(error: TenantRepositoryError) -> Self {
        match error {
            TenantRepositoryError::NotFound => Self::NotFound,
            TenantRepositoryError::TransactionConflict => Self::Conflict,
            other => Self::Internal(other.into()),
        }
    }
}

impl From<AuthorizationError> for TenantServiceError {
    fn from(error: AuthorizationError) -> Self {
        match error {
            AuthorizationError::Forbidden => Self::Forbidden,
            AuthorizationError::Internal(error) => Self::Internal(error),
        }
    }
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct PublicTenantInfo {
    pub id: TenantId,
    pub slug: TenantSlug,
}

impl From<Tenant> for PublicTenantInfo {
    fn from(value: Tenant) -> Self {
        Self {
            id: value.id,
            slug: value.slug,
        }
    }
}

pub struct TenantService {
    tenant_repository: Arc<dyn TenantRepository>,
    authorization: Arc<AuthorizationService>,
}

impl TenantService {
    pub fn new(
        tenant_repository: Arc<dyn TenantRepository>,
        authorization: Arc<AuthorizationService>,
    ) -> Self {
        Self {
            tenant_repository,
            authorization,
        }
    }

    async fn require_manager(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
    ) -> Result<(), TenantServiceError> {
        self.authorization
            .authorize(
                tenant_id,
                actor_id,
                &AccessRequirement::TenantRole(MANAGEMENT_ROLES),
            )
            .await?;

        Ok(())
    }

    /// Reads the authenticated user's tenant public info.
    pub async fn tenant_info(
        &self,
        tenant_id: TenantId,
    ) -> Result<PublicTenantInfo, TenantServiceError> {
        let tenant = self
            .tenant_repository
            .get(tenant_id)
            .await?
            .ok_or(TenantServiceError::NotFound)?;

        Ok(tenant.into())
    }

    /// Creates a user group in `tenant_id` for an authorized tenant manager.
    pub async fn create_group(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
        group: NewUserGroup,
    ) -> Result<UserGroup, TenantServiceError> {
        self.require_manager(tenant_id, actor_id).await?;

        Ok(self
            .tenant_repository
            .create_group(tenant_id, actor_id, group)
            .await?)
    }

    /// Reads one user group in `tenant_id` for an authorized tenant manager.
    pub async fn get_group(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
        id: GroupId,
    ) -> Result<UserGroup, TenantServiceError> {
        self.require_manager(tenant_id, actor_id).await?;

        self.tenant_repository
            .get_group(tenant_id, id)
            .await?
            .ok_or(TenantServiceError::NotFound)
    }

    /// Lists all user groups in `tenant_id` for an authorized tenant manager.
    pub async fn list_groups(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
    ) -> Result<Vec<UserGroup>, TenantServiceError> {
        self.require_manager(tenant_id, actor_id).await?;

        Ok(self.tenant_repository.list_groups(tenant_id).await?)
    }

    /// Replaces a user group's name and members for an authorized tenant manager.
    pub async fn update_group(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
        id: GroupId,
        group: NewUserGroup,
    ) -> Result<UserGroup, TenantServiceError> {
        self.require_manager(tenant_id, actor_id).await?;

        Ok(self
            .tenant_repository
            .update_group(tenant_id, id, group)
            .await?)
    }

    /// Deletes a user group in `tenant_id` for an authorized tenant manager.
    pub async fn delete_group(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
        id: GroupId,
    ) -> Result<(), TenantServiceError> {
        self.require_manager(tenant_id, actor_id).await?;

        self.tenant_repository
            .delete_group(tenant_id, id)
            .await?
            .ok_or(TenantServiceError::NotFound)?;

        Ok(())
    }
}
