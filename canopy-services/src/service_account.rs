//! Tenant service account lifecycle and token management.

use std::sync::Arc;

use canopy_protocol::{ApiScope, ApiTokenId, UserId};
use canopy_server_repositories::users::{
    NewServiceAccount, ServiceAccountPatch, User, UserKind, UserRepository, UserRepositoryError,
    UserRole,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub use canopy_server_repositories::users::UserStatus;

use crate::{
    authn::AuthenticatedPrincipal,
    authn::api_token::{
        ApiTokenService, ApiTokenServiceError, ApiTokenSummary, CreateApiToken, IssuedApiToken,
    },
    authz::{AccessRequirement, AuthorizationError, AuthorizationService},
};

mod description;
mod name;
#[cfg(test)]
mod tests;

pub use description::{InvalidServiceAccountDescription, ServiceAccountDescription};
pub use name::{InvalidServiceAccountName, ServiceAccountName};

const MANAGEMENT_ROLES: &[UserRole] = &[UserRole::Owner, UserRole::Admin];

/// Roles assignable to a service account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceAccountRole {
    Member,
    Admin,
}

impl From<ServiceAccountRole> for UserRole {
    fn from(value: ServiceAccountRole) -> Self {
        match value {
            ServiceAccountRole::Member => Self::Member,
            ServiceAccountRole::Admin => Self::Admin,
        }
    }
}

impl TryFrom<UserRole> for ServiceAccountRole {
    type Error = anyhow::Error;

    fn try_from(value: UserRole) -> anyhow::Result<Self> {
        match value {
            UserRole::Member => Ok(Self::Member),
            UserRole::Admin => Ok(Self::Admin),
            UserRole::Owner => Err(anyhow::anyhow!("service accounts cannot hold owner role")),
        }
    }
}

/// Service account record within a tenant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceAccount {
    pub id: UserId,
    pub display_name: String,
    pub description: Option<String>,
    pub role: ServiceAccountRole,
    pub status: UserStatus,
    pub created_by: Option<UserId>,
    pub created_at: DateTime<Utc>,
}

impl TryFrom<User> for ServiceAccount {
    type Error = anyhow::Error;

    fn try_from(user: User) -> anyhow::Result<Self> {
        if user.kind != UserKind::ServiceAccount {
            return Err(anyhow::anyhow!("user is not a service account"));
        }

        Ok(Self {
            id: user.id,
            display_name: user.profile.display_name,
            description: user.description,
            role: user.role.try_into()?,
            status: user.status,
            created_by: user.created_by,
            created_at: user.created_at,
        })
    }
}

/// Parameters for creating a service account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateServiceAccount {
    pub display_name: ServiceAccountName,
    pub description: Option<ServiceAccountDescription>,
    pub role: ServiceAccountRole,
}

/// Parameters for updating a service account.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateServiceAccount {
    pub display_name: Option<ServiceAccountName>,
    pub description: Option<Option<ServiceAccountDescription>>,
    pub role: Option<ServiceAccountRole>,
    pub status: Option<UserStatus>,
}

#[derive(Debug, thiserror::Error)]
pub enum ServiceAccountServiceError {
    #[error("tenant management role required")]
    Forbidden,
    #[error("credential lacks required scope: {0}")]
    InsufficientScope(ApiScope),
    #[error("service account was not found")]
    NotFound,
    #[error("service account is inactive")]
    InactiveServiceAccount,
    #[error("at least one valid scope is required")]
    EmptyScopes,
    #[error("requested scopes exceed service account role")]
    ForbiddenScope,
    #[error("token expiration must be in the future")]
    InvalidExpiration,
    #[error("api token was not found")]
    TokenNotFound,
    #[error("internal service account error: {0}")]
    Internal(#[source] anyhow::Error),
}

impl From<AuthorizationError> for ServiceAccountServiceError {
    fn from(error: AuthorizationError) -> Self {
        match error {
            AuthorizationError::Forbidden => Self::Forbidden,
            AuthorizationError::InsufficientScope(scope) => Self::InsufficientScope(scope),
            AuthorizationError::Internal(error) => Self::Internal(error),
        }
    }
}

impl From<UserRepositoryError> for ServiceAccountServiceError {
    fn from(error: UserRepositoryError) -> Self {
        match error {
            UserRepositoryError::NotFound => Self::NotFound,
            other => Self::Internal(other.into()),
        }
    }
}

impl From<ApiTokenServiceError> for ServiceAccountServiceError {
    fn from(error: ApiTokenServiceError) -> Self {
        match error {
            ApiTokenServiceError::EmptyScopes => Self::EmptyScopes,
            ApiTokenServiceError::ForbiddenScope => Self::ForbiddenScope,
            ApiTokenServiceError::InvalidExpiration => Self::InvalidExpiration,
            ApiTokenServiceError::NotFound => Self::TokenNotFound,
            ApiTokenServiceError::SessionRequired | ApiTokenServiceError::AccountUnavailable => {
                Self::Forbidden
            }
            ApiTokenServiceError::Internal(error) => Self::Internal(error),
        }
    }
}

pub struct ServiceAccountService {
    users: Arc<dyn UserRepository>,
    authorization: Arc<AuthorizationService>,
    api_tokens: Arc<ApiTokenService>,
}

impl ServiceAccountService {
    pub fn new(
        users: Arc<dyn UserRepository>,
        authorization: Arc<AuthorizationService>,
        api_tokens: Arc<ApiTokenService>,
    ) -> Self {
        Self {
            users,
            authorization,
            api_tokens,
        }
    }

    async fn require_manager(
        &self,
        principal: &AuthenticatedPrincipal,
        scope: ApiScope,
    ) -> Result<(), ServiceAccountServiceError> {
        self.authorization
            .authorize(
                principal,
                &AccessRequirement::TenantRole {
                    roles: MANAGEMENT_ROLES,
                    scope,
                },
            )
            .await?;

        Ok(())
    }

    async fn load_service_account(
        &self,
        principal: &AuthenticatedPrincipal,
        id: UserId,
    ) -> Result<User, ServiceAccountServiceError> {
        let user = self
            .users
            .get(principal.tenant_id, id)
            .await?
            .filter(|user| user.kind == UserKind::ServiceAccount)
            .ok_or(ServiceAccountServiceError::NotFound)?;

        Ok(user)
    }

    /// Creates a new active service account in the caller's tenant.
    pub async fn create(
        &self,
        principal: &AuthenticatedPrincipal,
        request: CreateServiceAccount,
    ) -> Result<ServiceAccount, ServiceAccountServiceError> {
        self.require_manager(principal, ApiScope::AdminWrite)
            .await?;

        let new_account = NewServiceAccount {
            display_name: request.display_name.into(),
            description: request.description.map(Into::into),
            role: request.role.into(),
            created_by: Some(principal.user_id),
        };

        let created = self
            .users
            .create_service_account(principal.tenant_id, new_account)
            .await?;

        created
            .try_into()
            .map_err(ServiceAccountServiceError::Internal)
    }

    /// Lists all service accounts in the caller's tenant.
    pub async fn list(
        &self,
        principal: &AuthenticatedPrincipal,
    ) -> Result<Vec<ServiceAccount>, ServiceAccountServiceError> {
        self.require_manager(principal, ApiScope::AdminRead).await?;

        let rows = self
            .users
            .list_service_accounts(principal.tenant_id)
            .await?;

        rows.into_iter()
            .map(TryInto::try_into)
            .collect::<anyhow::Result<Vec<_>>>()
            .map_err(ServiceAccountServiceError::Internal)
    }

    /// Reads one service account in the caller's tenant.
    pub async fn get(
        &self,
        principal: &AuthenticatedPrincipal,
        id: UserId,
    ) -> Result<ServiceAccount, ServiceAccountServiceError> {
        self.require_manager(principal, ApiScope::AdminRead).await?;

        let user = self.load_service_account(principal, id).await?;

        user.try_into()
            .map_err(ServiceAccountServiceError::Internal)
    }

    /// Updates mutable fields on a service account in the caller's tenant.
    pub async fn update(
        &self,
        principal: &AuthenticatedPrincipal,
        id: UserId,
        update: UpdateServiceAccount,
    ) -> Result<ServiceAccount, ServiceAccountServiceError> {
        self.require_manager(principal, ApiScope::AdminWrite)
            .await?;

        let patch = ServiceAccountPatch {
            display_name: update.display_name.map(Into::into),
            description: update.description.map(|value| value.map(Into::into)),
            role: update.role.map(Into::into),
            status: update.status,
        };

        let updated = self
            .users
            .update_service_account(principal.tenant_id, id, patch)
            .await?;

        updated
            .try_into()
            .map_err(ServiceAccountServiceError::Internal)
    }

    /// Deletes a service account and cascades its API tokens and memberships.
    pub async fn delete(
        &self,
        principal: &AuthenticatedPrincipal,
        id: UserId,
    ) -> Result<(), ServiceAccountServiceError> {
        self.require_manager(principal, ApiScope::AdminWrite)
            .await?;

        self.users
            .delete_service_account(principal.tenant_id, id)
            .await?
            .ok_or(ServiceAccountServiceError::NotFound)?;

        Ok(())
    }

    /// Issues an API token for an active service account.
    pub async fn create_token(
        &self,
        principal: &AuthenticatedPrincipal,
        id: UserId,
        request: CreateApiToken,
    ) -> Result<IssuedApiToken, ServiceAccountServiceError> {
        self.require_manager(principal, ApiScope::AdminWrite)
            .await?;

        let user = self.load_service_account(principal, id).await?;

        if user.status != UserStatus::Active {
            return Err(ServiceAccountServiceError::InactiveServiceAccount);
        }

        Ok(self
            .api_tokens
            .issue_for_user(principal.tenant_id, &user, Some(principal.user_id), request)
            .await?)
    }

    /// Lists API tokens issued for a service account.
    pub async fn list_tokens(
        &self,
        principal: &AuthenticatedPrincipal,
        id: UserId,
    ) -> Result<Vec<ApiTokenSummary>, ServiceAccountServiceError> {
        self.require_manager(principal, ApiScope::AdminRead).await?;

        self.load_service_account(principal, id).await?;

        Ok(self
            .api_tokens
            .list_for_user(principal.tenant_id, id)
            .await?)
    }

    /// Revokes an API token issued for a service account.
    pub async fn revoke_token(
        &self,
        principal: &AuthenticatedPrincipal,
        id: UserId,
        token_id: ApiTokenId,
    ) -> Result<(), ServiceAccountServiceError> {
        self.require_manager(principal, ApiScope::AdminWrite)
            .await?;

        self.load_service_account(principal, id).await?;

        Ok(self
            .api_tokens
            .revoke_for_user(principal.tenant_id, id, token_id)
            .await?)
    }
}
