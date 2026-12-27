use std::{path::PathBuf, sync::Arc};

use async_trait::async_trait;
use canopy_protocol::{JsonObject, PluginName, TenantId};
use canopy_server_repositories::{
    plugin::InstalledPlugin,
    tenant::{AuthConfig, NewTenant, Tenant, TenantRepository, TenantRepositoryError, TenantSlug},
    users::{
        HumanDetails, NewUser, UserDetails, UserKind, UserRepository, UserRepositoryError, UserRole,
    },
};

use crate::{
    authn::{
        IssuedPasskeySetupLink, PasskeyService, PasskeyServiceError,
        oauth::{OAuthServer, OAuthServerError, first_party_clients},
    },
    plugins::{PluginDataService, PluginDataServiceError},
    tenant::{EnsureTenant, TenantService, TenantServiceError},
};

#[cfg(test)]
mod tests;

const DEFAULT_TENANT_SLUG: &str = "default";

/// Outbound port for synchronizing server-wide default plugin archives.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait DefaultPluginSyncer: Send + Sync {
    async fn sync_default_plugins(
        &self,
        archives: Vec<PathBuf>,
    ) -> Result<Vec<InstalledPlugin>, PluginDataServiceError>;
}

#[async_trait]
impl DefaultPluginSyncer for PluginDataService {
    async fn sync_default_plugins(
        &self,
        archives: Vec<PathBuf>,
    ) -> Result<Vec<InstalledPlugin>, PluginDataServiceError> {
        PluginDataService::sync_default_plugins(self, archives).await
    }
}

/// Outbound port for creating or ensuring tenants during bootstrap.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait TenantBootstrapper: Send + Sync {
    async fn create_tenant(&self, spec: EnsureTenant) -> Result<Tenant, TenantServiceError>;

    async fn ensure_tenants(
        &self,
        tenants: Vec<EnsureTenant>,
    ) -> Result<Vec<Tenant>, TenantServiceError>;
}

#[async_trait]
impl TenantBootstrapper for TenantService {
    async fn create_tenant(&self, spec: EnsureTenant) -> Result<Tenant, TenantServiceError> {
        TenantService::create_tenant(self, spec).await
    }

    async fn ensure_tenants(
        &self,
        tenants: Vec<EnsureTenant>,
    ) -> Result<Vec<Tenant>, TenantServiceError> {
        TenantService::ensure_tenants(self, tenants).await
    }
}

/// Outbound port for inspecting passkey registration state and issuing setup links.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait PasskeyBootstrapper: Send + Sync {
    async fn has_any_passkeys(&self, tenant_id: TenantId) -> Result<bool, PasskeyServiceError>;

    async fn create_setup_link_for_tenant(
        &self,
        tenant_slug: &TenantSlug,
    ) -> Result<IssuedPasskeySetupLink, PasskeyServiceError>;
}

#[async_trait]
impl PasskeyBootstrapper for PasskeyService {
    async fn has_any_passkeys(&self, tenant_id: TenantId) -> Result<bool, PasskeyServiceError> {
        PasskeyService::has_any_passkeys(self, tenant_id).await
    }

    async fn create_setup_link_for_tenant(
        &self,
        tenant_slug: &TenantSlug,
    ) -> Result<IssuedPasskeySetupLink, PasskeyServiceError> {
        PasskeyService::create_setup_link_for_tenant(self, Some(tenant_slug)).await
    }
}

/// Initial owner identity used when provisioning a passkey tenant with no human users.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootstrapOwnerIdentity {
    pub display_name: String,
    pub email: String,
}

/// Tenant provisioning mode for [`ServerBootstrapService::bootstrap`].
#[derive(Debug, Clone)]
pub enum BootstrapTenantStrategy {
    /// Ensure every configured static tenant exists.
    Static(Vec<EnsureTenant>),
    /// Create a `default` passkey tenant when no tenants exist yet.
    ZeroConfLocal {
        root_plugin: PluginName,
        root_config: JsonObject,
    },
    /// Do not create or inspect tenants.
    None,
}

/// Inputs for [`ServerBootstrapService::bootstrap`].
#[derive(Debug, Clone)]
pub struct ServerBootstrapRequest {
    pub default_plugin_archives: Vec<PathBuf>,
    pub tenants: BootstrapTenantStrategy,
    pub owner_identity: BootstrapOwnerIdentity,
    pub issue_setup_links: bool,
}

/// Outputs produced by [`ServerBootstrapService::bootstrap`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerBootstrapReport {
    pub pending_passkey_setup_links: Vec<IssuedPasskeySetupLink>,
}

/// Errors returned by [`ServerBootstrapService`].
#[derive(Debug, thiserror::Error)]
pub enum ServerBootstrapError {
    #[error("default root plugin '{0}' is not installed")]
    RootPluginNotFound(PluginName),
    #[error("server bootstrap failed: {0}")]
    Internal(#[source] anyhow::Error),
}

impl From<OAuthServerError> for ServerBootstrapError {
    fn from(error: OAuthServerError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<PluginDataServiceError> for ServerBootstrapError {
    fn from(error: PluginDataServiceError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<TenantServiceError> for ServerBootstrapError {
    fn from(error: TenantServiceError) -> Self {
        match error {
            TenantServiceError::RootPluginNotFound(name) => Self::RootPluginNotFound(name),
            other => Self::Internal(other.into()),
        }
    }
}

impl From<PasskeyServiceError> for ServerBootstrapError {
    fn from(error: PasskeyServiceError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<TenantRepositoryError> for ServerBootstrapError {
    fn from(error: TenantRepositoryError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<UserRepositoryError> for ServerBootstrapError {
    fn from(error: UserRepositoryError) -> Self {
        Self::Internal(error.into())
    }
}

/// Orchestrates startup and migration state initialization (OAuth clients, default plugins,
/// tenants, and passkey owner setup).
pub struct ServerBootstrapService {
    oauth_server: Arc<dyn OAuthServer>,
    tenant_repository: Arc<dyn TenantRepository>,
    user_repository: Arc<dyn UserRepository>,
    plugins: Arc<dyn DefaultPluginSyncer>,
    tenants: Arc<dyn TenantBootstrapper>,
    passkeys: Arc<dyn PasskeyBootstrapper>,
}

impl ServerBootstrapService {
    pub fn new(
        oauth_server: Arc<dyn OAuthServer>,
        tenant_repository: Arc<dyn TenantRepository>,
        user_repository: Arc<dyn UserRepository>,
        plugins: Arc<dyn DefaultPluginSyncer>,
        tenants: Arc<dyn TenantBootstrapper>,
        passkeys: Arc<dyn PasskeyBootstrapper>,
    ) -> Self {
        Self {
            oauth_server,
            tenant_repository,
            user_repository,
            plugins,
            tenants,
            passkeys,
        }
    }

    /// Runs idempotent startup bootstrap steps and returns any newly issued passkey setup links.
    #[tracing::instrument(skip_all, fields(issue_setup_links = request.issue_setup_links))]
    pub async fn bootstrap(
        &self,
        request: ServerBootstrapRequest,
    ) -> Result<ServerBootstrapReport, ServerBootstrapError> {
        let clients = first_party_clients().map_err(ServerBootstrapError::Internal)?;

        for client in clients {
            self.oauth_server.register_client(client).await?;
        }

        self.plugins
            .sync_default_plugins(request.default_plugin_archives)
            .await?;

        let mut pending_passkey_setup_links = Vec::new();

        match request.tenants {
            BootstrapTenantStrategy::Static(static_tenants) => {
                let ensured = self.tenants.ensure_tenants(static_tenants).await?;

                for tenant in &ensured {
                    if let Some(link) = self
                        .ensure_passkey_tenant_bootstrap(
                            tenant,
                            &request.owner_identity,
                            request.issue_setup_links,
                        )
                        .await?
                    {
                        pending_passkey_setup_links.push(link);
                    }
                }
            }
            BootstrapTenantStrategy::ZeroConfLocal {
                root_plugin,
                root_config,
            } => {
                if let Some(tenant) = self
                    .ensure_zeroconf_local_tenant(root_plugin, root_config)
                    .await?
                    && let Some(link) = self
                        .ensure_passkey_tenant_bootstrap(
                            &tenant,
                            &request.owner_identity,
                            request.issue_setup_links,
                        )
                        .await?
                {
                    pending_passkey_setup_links.push(link);
                }
            }
            BootstrapTenantStrategy::None => {}
        }

        Ok(ServerBootstrapReport {
            pending_passkey_setup_links,
        })
    }

    async fn ensure_zeroconf_local_tenant(
        &self,
        root_plugin: PluginName,
        root_config: JsonObject,
    ) -> Result<Option<Tenant>, ServerBootstrapError> {
        let default_slug: TenantSlug = DEFAULT_TENANT_SLUG
            .parse()
            .expect("valid default tenant slug");

        let existing = self.tenant_repository.list().await?;

        if existing.is_empty() {
            let spec = EnsureTenant {
                tenant: NewTenant {
                    slug: default_slug.clone(),
                    auth: AuthConfig::Passkey,
                },
                root_plugin,
                root_config,
            };

            let tenant = match self.tenants.create_tenant(spec).await {
                Ok(created) => created,
                Err(TenantServiceError::Conflict) => self
                    .tenant_repository
                    .get_by_slug(&default_slug)
                    .await?
                    .ok_or_else(|| {
                        ServerBootstrapError::Internal(anyhow::anyhow!(
                            "default tenant disappeared after creation conflict"
                        ))
                    })?,
                Err(error) => return Err(error.into()),
            };

            return Ok(Some(tenant));
        }

        Ok(existing
            .into_iter()
            .find(|tenant| tenant.slug == default_slug))
    }

    async fn ensure_passkey_tenant_bootstrap(
        &self,
        tenant: &Tenant,
        owner_identity: &BootstrapOwnerIdentity,
        issue_setup_link: bool,
    ) -> Result<Option<IssuedPasskeySetupLink>, ServerBootstrapError> {
        if !matches!(tenant.auth, AuthConfig::Passkey) {
            return Ok(None);
        }

        let humans = self
            .user_repository
            .list(tenant.id, Some(UserKind::Human))
            .await?;

        if humans.is_empty() {
            self.user_repository
                .create(
                    tenant.id,
                    NewUser {
                        display_name: owner_identity.display_name.clone(),
                        role: UserRole::Owner,
                        details: UserDetails::Human(HumanDetails {
                            email: owner_identity.email.clone(),
                            email_verified: true,
                        }),
                    },
                )
                .await?;
        }

        if issue_setup_link && !self.passkeys.has_any_passkeys(tenant.id).await? {
            let link = self
                .passkeys
                .create_setup_link_for_tenant(&tenant.slug)
                .await?;

            return Ok(Some(link));
        }

        Ok(None)
    }
}
