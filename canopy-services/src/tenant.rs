use std::sync::Arc;

use canopy_protocol::{ApiScope, ApiTokenId, JsonObject, PluginName, UserId};
use canopy_server_repositories::{
    plugin::NewPluginInstance,
    tenant::{Tenant, TenantRepository, TenantRepositoryError},
    users::{
        NewUser, ServiceAccountDetails, User, UserDetails, UserDetailsPatch, UserKind, UserPatch,
        UserRepository, UserRepositoryError, UserRole,
    },
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub use canopy_server_repositories::{
    tenant::{
        AuthConfig, GroupId, NewTenant, NewUserGroup, TenantCreationTransaction, TenantId,
        TenantOidcConfig, TenantSlug, UserGroup,
    },
    users::UserStatus,
};

use crate::{
    authn::AuthenticatedPrincipal,
    authz::{AuthorizationError, AuthorizationService},
    user::{ApiTokenSummary, CreateApiToken, IssuedApiToken, UserService, UserServiceError},
};

mod service_account_description;
mod service_account_name;
#[cfg(test)]
mod tests;

pub use service_account_description::{
    InvalidServiceAccountDescription, ServiceAccountDescription,
    ServiceAccountDescription as AccountDescription,
};
pub use service_account_name::{
    InvalidServiceAccountName, ServiceAccountName, ServiceAccountName as AccountName,
};

/// Specification for ensuring a tenant exists with its initial root plugin.
#[derive(Debug, Clone)]
pub struct EnsureTenant {
    pub tenant: NewTenant,
    pub root_plugin: PluginName,
    pub root_config: JsonObject,
}

fn system_user_id() -> UserId {
    UserId::from(Uuid::nil())
}

/// Roles assignable to a managed non-human account (service account or agent).
pub type ManagedAccountRole = ServiceAccountRole;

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
        let UserDetails::ServiceAccount(details) = user.details else {
            return Err(anyhow::anyhow!("user is not a service account"));
        };

        Ok(Self {
            id: user.id,
            display_name: user.display_name,
            description: details.description,
            role: user.role.try_into()?,
            status: user.status,
            created_by: details.created_by,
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
pub enum TenantServiceError {
    #[error("tenant management role required")]
    Forbidden,
    #[error("credential lacks required scope: {0}")]
    InsufficientScope(ApiScope),
    #[error("tenant, group, account, or member not found")]
    NotFound,
    #[error("tenant update conflicted")]
    Conflict,
    #[error("account is inactive")]
    InactiveServiceAccount,
    #[error("at least one valid scope is required")]
    EmptyScopes,
    #[error("requested scopes exceed account role")]
    ForbiddenScope,
    #[error("token expiration must be in the future")]
    InvalidExpiration,
    #[error("api token was not found")]
    TokenNotFound,
    #[error("default root plugin '{0}' is not installed")]
    RootPluginNotFound(PluginName),
    #[error("internal error: {0}")]
    Internal(#[source] anyhow::Error),
}

impl From<TenantRepositoryError> for TenantServiceError {
    fn from(error: TenantRepositoryError) -> Self {
        match error {
            TenantRepositoryError::NotFound => Self::NotFound,
            TenantRepositoryError::SlugConflict | TenantRepositoryError::TransactionConflict => {
                Self::Conflict
            }
            other => Self::Internal(other.into()),
        }
    }
}

impl From<UserRepositoryError> for TenantServiceError {
    fn from(error: UserRepositoryError) -> Self {
        match error {
            UserRepositoryError::NotFound => Self::NotFound,
            other => Self::Internal(other.into()),
        }
    }
}

impl From<AuthorizationError> for TenantServiceError {
    fn from(error: AuthorizationError) -> Self {
        match error {
            AuthorizationError::Forbidden => Self::Forbidden,
            AuthorizationError::InsufficientScope(scope) => Self::InsufficientScope(scope),
            AuthorizationError::Internal(error) => Self::Internal(error),
        }
    }
}

impl From<UserServiceError> for TenantServiceError {
    fn from(error: UserServiceError) -> Self {
        match error {
            UserServiceError::EmptyScopes => Self::EmptyScopes,
            UserServiceError::ForbiddenScope => Self::ForbiddenScope,
            UserServiceError::InvalidExpiration => Self::InvalidExpiration,
            UserServiceError::TokenNotFound => Self::TokenNotFound,
            UserServiceError::NotFound => Self::NotFound,
            UserServiceError::InactiveUser => Self::InactiveServiceAccount,
            UserServiceError::SessionRequired => Self::Forbidden,
            UserServiceError::BatchTooLarge => {
                Self::Internal(anyhow::anyhow!("unexpected user batch error"))
            }
            UserServiceError::InvalidImageMediaType => {
                Self::Internal(anyhow::anyhow!("unexpected profile image media type error"))
            }
            UserServiceError::Internal(error) => Self::Internal(error),
        }
    }
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct TenantInfo {
    pub id: TenantId,
    pub slug: TenantSlug,
}

impl From<Tenant> for TenantInfo {
    fn from(value: Tenant) -> Self {
        Self {
            id: value.id,
            slug: value.slug,
        }
    }
}

pub struct TenantService {
    tenant_repository: Arc<dyn TenantRepository>,
    user_repository: Arc<dyn UserRepository>,
    authorization: Arc<AuthorizationService>,
    users: Arc<UserService>,
}

impl TenantService {
    pub fn new(
        tenant_repository: Arc<dyn TenantRepository>,
        user_repository: Arc<dyn UserRepository>,
        authorization: Arc<AuthorizationService>,
        users: Arc<UserService>,
    ) -> Self {
        Self {
            tenant_repository,
            user_repository,
            authorization,
            users,
        }
    }

    async fn load_service_account(
        &self,
        principal: &AuthenticatedPrincipal,
        id: UserId,
    ) -> Result<User, TenantServiceError> {
        let user = self
            .user_repository
            .get(principal.tenant_id, id)
            .await?
            .filter(|user| matches!(user.details, UserDetails::ServiceAccount(_)))
            .ok_or(TenantServiceError::NotFound)?;

        Ok(user)
    }

    /// Creates a new tenant and its required initial root plugin instance atomically.
    #[tracing::instrument(skip_all, fields(slug = %spec.tenant.slug))]
    pub async fn create_tenant(&self, spec: EnsureTenant) -> Result<Tenant, TenantServiceError> {
        let mut tx = self.tenant_repository.begin_create(spec.tenant).await?;

        let installed = tx
            .get_default_plugin(&spec.root_plugin)
            .await?
            .ok_or_else(|| TenantServiceError::RootPluginNotFound(spec.root_plugin.clone()))?;

        tx.set_root_plugin_instance(
            system_user_id(),
            NewPluginInstance {
                plugin: installed.name,
                parent: None,
                config: spec.root_config,
                metadata: JsonObject::new(),
            },
        )
        .await?;

        let tenant = tx.commit().await?;

        tracing::info!(tenant_id = %tenant.id, slug = %tenant.slug, "created tenant");

        Ok(tenant)
    }

    /// Ensures each configured tenant exists, creating missing entries with their initial root
    /// plugin and returning all resolved tenants.
    #[tracing::instrument(skip_all, fields(count = tenants.len()))]
    pub async fn ensure_tenants(
        &self,
        tenants: Vec<EnsureTenant>,
    ) -> Result<Vec<Tenant>, TenantServiceError> {
        let mut ensured = Vec::with_capacity(tenants.len());

        for spec in tenants {
            if let Some(existing) = self
                .tenant_repository
                .get_by_slug(&spec.tenant.slug)
                .await?
            {
                ensured.push(existing);
                continue;
            }

            let slug = spec.tenant.slug.clone();

            match self.create_tenant(spec).await {
                Ok(created) => ensured.push(created),
                Err(TenantServiceError::Conflict) => {
                    let existing = self
                        .tenant_repository
                        .get_by_slug(&slug)
                        .await?
                        .ok_or(TenantServiceError::NotFound)?;

                    ensured.push(existing);
                }
                Err(error) => return Err(error),
            }
        }

        Ok(ensured)
    }

    /// Reads the authenticated user's tenant public info.
    #[tracing::instrument(skip_all, fields(%tenant_id))]
    pub async fn tenant_info(&self, tenant_id: TenantId) -> Result<TenantInfo, TenantServiceError> {
        let tenant = self
            .tenant_repository
            .get(tenant_id)
            .await?
            .ok_or(TenantServiceError::NotFound)?;

        Ok(tenant.into())
    }

    /// Creates a user group in `tenant_id` for an authorized tenant manager.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id)
    )]
    pub async fn create_group(
        &self,
        principal: &AuthenticatedPrincipal,
        group: NewUserGroup,
    ) -> Result<UserGroup, TenantServiceError> {
        self.authorization
            .authorize_tenant_manager(principal, ApiScope::AdminWrite)
            .await?;

        Ok(self
            .tenant_repository
            .create_group(principal.tenant_id, principal.user_id, group)
            .await?)
    }

    /// Reads one user group in `tenant_id` for an authorized tenant manager.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, group_id = %id)
    )]
    pub async fn get_group(
        &self,
        principal: &AuthenticatedPrincipal,
        id: GroupId,
    ) -> Result<UserGroup, TenantServiceError> {
        self.authorization
            .authorize_tenant_manager(principal, ApiScope::AdminRead)
            .await?;

        self.tenant_repository
            .get_group(principal.tenant_id, id)
            .await?
            .ok_or(TenantServiceError::NotFound)
    }

    /// Lists all user groups in `tenant_id` for an authorized tenant manager.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id)
    )]
    pub async fn list_groups(
        &self,
        principal: &AuthenticatedPrincipal,
    ) -> Result<Vec<UserGroup>, TenantServiceError> {
        self.authorization
            .authorize_tenant_manager(principal, ApiScope::AdminRead)
            .await?;

        Ok(self
            .tenant_repository
            .list_groups(principal.tenant_id)
            .await?)
    }

    /// Replaces a user group's name and members for an authorized tenant manager.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, group_id = %id)
    )]
    pub async fn update_group(
        &self,
        principal: &AuthenticatedPrincipal,
        id: GroupId,
        group: NewUserGroup,
    ) -> Result<UserGroup, TenantServiceError> {
        self.authorization
            .authorize_tenant_manager(principal, ApiScope::AdminWrite)
            .await?;

        Ok(self
            .tenant_repository
            .update_group(principal.tenant_id, id, group)
            .await?)
    }

    /// Deletes a user group in `tenant_id` for an authorized tenant manager.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, group_id = %id)
    )]
    pub async fn delete_group(
        &self,
        principal: &AuthenticatedPrincipal,
        id: GroupId,
    ) -> Result<(), TenantServiceError> {
        self.authorization
            .authorize_tenant_manager(principal, ApiScope::AdminWrite)
            .await?;

        self.tenant_repository
            .delete_group(principal.tenant_id, id)
            .await?
            .ok_or(TenantServiceError::NotFound)?;

        Ok(())
    }

    /// Creates a new active service account in the caller's tenant.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id)
    )]
    pub async fn create_service_account(
        &self,
        principal: &AuthenticatedPrincipal,
        request: CreateServiceAccount,
    ) -> Result<ServiceAccount, TenantServiceError> {
        self.authorization
            .authorize_tenant_manager(principal, ApiScope::AdminWrite)
            .await?;

        let new_account = NewUser {
            display_name: request.display_name.into(),
            role: request.role.into(),
            details: UserDetails::ServiceAccount(ServiceAccountDetails {
                description: request.description.map(Into::into),
                created_by: Some(principal.user_id),
            }),
        };

        let created = self
            .user_repository
            .create(principal.tenant_id, new_account)
            .await?;

        tracing::info!(
            tenant_id = %principal.tenant_id,
            service_account_id = %created.id,
            "created service account"
        );

        created.try_into().map_err(TenantServiceError::Internal)
    }

    /// Lists all service accounts in the caller's tenant.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id)
    )]
    pub async fn list_service_accounts(
        &self,
        principal: &AuthenticatedPrincipal,
    ) -> Result<Vec<ServiceAccount>, TenantServiceError> {
        self.authorization
            .authorize_tenant_manager(principal, ApiScope::AdminRead)
            .await?;

        let rows = self
            .user_repository
            .list(principal.tenant_id, Some(UserKind::ServiceAccount))
            .await?;

        rows.into_iter()
            .map(TryInto::try_into)
            .collect::<anyhow::Result<Vec<_>>>()
            .map_err(TenantServiceError::Internal)
    }

    /// Reads one service account in the caller's tenant.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, service_account_id = %id)
    )]
    pub async fn get_service_account(
        &self,
        principal: &AuthenticatedPrincipal,
        id: UserId,
    ) -> Result<ServiceAccount, TenantServiceError> {
        self.authorization
            .authorize_tenant_manager(principal, ApiScope::AdminRead)
            .await?;

        let user = self.load_service_account(principal, id).await?;

        user.try_into().map_err(TenantServiceError::Internal)
    }

    /// Updates mutable fields on a service account in the caller's tenant.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, service_account_id = %id)
    )]
    pub async fn update_service_account(
        &self,
        principal: &AuthenticatedPrincipal,
        id: UserId,
        update: UpdateServiceAccount,
    ) -> Result<ServiceAccount, TenantServiceError> {
        self.authorization
            .authorize_tenant_manager(principal, ApiScope::AdminWrite)
            .await?;

        self.load_service_account(principal, id).await?;

        let description = update.description.map(|value| value.map(Into::into));

        let patch = UserPatch {
            display_name: update.display_name.map(Into::into),
            role: update.role.map(Into::into),
            status: update.status,
            details: description.map(|description| UserDetailsPatch::ServiceAccount {
                description: Some(description),
            }),
        };

        let updated = self
            .user_repository
            .update(principal.tenant_id, id, patch)
            .await?;

        updated.try_into().map_err(TenantServiceError::Internal)
    }

    /// Deletes a service account and cascades its API tokens and memberships.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, service_account_id = %id)
    )]
    pub async fn delete_service_account(
        &self,
        principal: &AuthenticatedPrincipal,
        id: UserId,
    ) -> Result<(), TenantServiceError> {
        self.authorization
            .authorize_tenant_manager(principal, ApiScope::AdminWrite)
            .await?;

        self.load_service_account(principal, id).await?;

        self.user_repository
            .delete(principal.tenant_id, id)
            .await?
            .ok_or(TenantServiceError::NotFound)?;

        tracing::info!(
            tenant_id = %principal.tenant_id,
            service_account_id = %id,
            "deleted service account"
        );

        Ok(())
    }

    /// Issues an API token for an active service account.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, service_account_id = %id)
    )]
    pub async fn create_service_account_token(
        &self,
        principal: &AuthenticatedPrincipal,
        id: UserId,
        request: CreateApiToken,
    ) -> Result<IssuedApiToken, TenantServiceError> {
        self.authorization
            .authorize_tenant_manager(principal, ApiScope::AdminWrite)
            .await?;

        let user = self.load_service_account(principal, id).await?;

        if user.status != UserStatus::Active {
            return Err(TenantServiceError::InactiveServiceAccount);
        }

        Ok(self
            .users
            .issue_api_token_for_user(
                principal.tenant_id,
                &user,
                Some(principal.user_id),
                None,
                request,
            )
            .await?)
    }

    /// Lists API tokens issued for a service account.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, service_account_id = %id)
    )]
    pub async fn list_service_account_tokens(
        &self,
        principal: &AuthenticatedPrincipal,
        id: UserId,
    ) -> Result<Vec<ApiTokenSummary>, TenantServiceError> {
        self.authorization
            .authorize_tenant_manager(principal, ApiScope::AdminRead)
            .await?;

        self.load_service_account(principal, id).await?;

        Ok(self
            .users
            .list_api_tokens_for_user(principal.tenant_id, id)
            .await?)
    }

    /// Revokes an API token issued for a service account.
    #[tracing::instrument(
        skip_all,
        fields(
            tenant_id = %principal.tenant_id,
            user_id = %principal.user_id,
            service_account_id = %id,
            %token_id,
        )
    )]
    pub async fn revoke_service_account_token(
        &self,
        principal: &AuthenticatedPrincipal,
        id: UserId,
        token_id: ApiTokenId,
    ) -> Result<(), TenantServiceError> {
        self.authorization
            .authorize_tenant_manager(principal, ApiScope::AdminWrite)
            .await?;

        self.load_service_account(principal, id).await?;

        Ok(self
            .users
            .revoke_api_token_for_user(principal.tenant_id, id, token_id)
            .await?)
    }
}
