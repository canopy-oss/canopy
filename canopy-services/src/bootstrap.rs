use std::sync::Arc;

use canopy_server_repositories::{
    plugin::{PluginRepository, PluginRepositoryError},
    tenant::{TenantRepository, TenantRepositoryError},
    users::{UserRepository, UserRepositoryError},
};
use futures::future::OptionFuture;

use crate::{rpc::PluginDescription, tenant::TenantInfo, user::UserProfile};

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct ClientBootstrap {
    pub user_profile: UserProfile,
    pub tenant_info: TenantInfo,
    pub root_plugin: PluginDescription,
}

#[derive(Debug, thiserror::Error)]
pub enum BootstrapServiceError {
    #[error("user not found")]
    UserNotFound,
    #[error("tenant not found")]
    TenantNotFound,
    #[error("tenant has not completed setup")]
    TenantMissingSetup,
    #[error("internal error: {0}")]
    Internal(anyhow::Error),
}

impl From<PluginRepositoryError> for BootstrapServiceError {
    fn from(value: PluginRepositoryError) -> Self {
        Self::Internal(value.into())
    }
}

impl From<UserRepositoryError> for BootstrapServiceError {
    fn from(value: UserRepositoryError) -> Self {
        Self::Internal(value.into())
    }
}

impl From<TenantRepositoryError> for BootstrapServiceError {
    fn from(value: TenantRepositoryError) -> Self {
        Self::Internal(value.into())
    }
}

pub struct BootstrapService {
    user_repository: Arc<dyn UserRepository>,
    tenant_repository: Arc<dyn TenantRepository>,
    plugin_repository: Arc<dyn PluginRepository>,
}

impl BootstrapService {
    pub fn new(
        user_repository: Arc<dyn UserRepository>,
        tenant_repository: Arc<dyn TenantRepository>,
        plugin_repository: Arc<dyn PluginRepository>,
    ) -> Self {
        Self {
            user_repository,
            tenant_repository,
            plugin_repository,
        }
    }

    /// Load the authenticated user's profile and their tenant's root plugin.
    pub async fn client_bootstrap_info(
        &self,
        principal: &crate::authn::AuthenticatedPrincipal,
    ) -> Result<ClientBootstrap, BootstrapServiceError> {
        let tenant_id = principal.tenant_id;
        let user_id = principal.user_id;

        let tenant = self
            .tenant_repository
            .get(tenant_id)
            .await?
            .ok_or(BootstrapServiceError::TenantNotFound)?;

        let user = self
            .user_repository
            .get(tenant_id, user_id)
            .await?
            .ok_or(BootstrapServiceError::UserNotFound)?;

        let root_plugin = OptionFuture::from(
            tenant
                .root_plugin_instance
                .map(|instance| self.plugin_repository.get_instance(tenant_id, instance)),
        )
        .await
        .transpose()?
        .flatten()
        .map(PluginDescription::from)
        .ok_or(BootstrapServiceError::TenantMissingSetup)?;

        Ok(ClientBootstrap {
            user_profile: user.into(),
            tenant_info: tenant.into(),
            root_plugin,
        })
    }
}
