use std::sync::Arc;

use canopy_server_repositories::{
    plugin_instance::{PluginInstanceRepository, PluginInstanceRepositoryError},
    tenant::{TenantId, TenantRepository, TenantRepositoryError},
    users::{UserId, UserRepository, UserRepositoryError},
};
use futures::future::OptionFuture;

use crate::{rpc::PublicPluginInstance, tenant::PublicTenantInfo, user::PublicUserProfile};

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct ClientBootstrap {
    pub user_profile: PublicUserProfile,
    pub tenant_info: PublicTenantInfo,
    pub root_plugin: Option<PublicPluginInstance>,
}

#[derive(Debug, thiserror::Error)]
pub enum BootstrapServiceError {
    #[error("user not found")]
    UserNotFound,
    #[error("tenant not found")]
    TenantNotFound,
    #[error("internal error: {0}")]
    Internal(anyhow::Error),
}

impl From<PluginInstanceRepositoryError> for BootstrapServiceError {
    fn from(value: PluginInstanceRepositoryError) -> Self {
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
    plugin_instance_repository: Arc<dyn PluginInstanceRepository>,
}

impl BootstrapService {
    pub fn new(
        user_repository: Arc<dyn UserRepository>,
        tenant_repository: Arc<dyn TenantRepository>,
        plugin_instance_repository: Arc<dyn PluginInstanceRepository>,
    ) -> Self {
        Self {
            user_repository,
            tenant_repository,
            plugin_instance_repository,
        }
    }

    /// Load the authenticated user's profile and their tenant's root plugin.
    pub async fn client_bootstrap_info(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<ClientBootstrap, BootstrapServiceError> {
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
                .map(|instance| self.plugin_instance_repository.get(tenant_id, instance)),
        )
        .await
        .transpose()?
        .flatten()
        .map(PublicPluginInstance::from);

        Ok(ClientBootstrap {
            user_profile: user.into(),
            tenant_info: tenant.into(),
            root_plugin,
        })
    }
}
