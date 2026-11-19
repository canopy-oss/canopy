use anyhow::anyhow;
use async_trait::async_trait;
use surrealdb::types::{RecordId, SurrealValue};

use crate::{
    plugin_instance::PluginInstanceId,
    surreal_db::SurrealClientPool,
    tenant::{
        AuthConfig, NewTenant, Tenant, TenantId, TenantOidcConfig, TenantRepository,
        TenantRepositoryError, TenantSlug,
    },
};

impl From<surrealdb::Error> for TenantRepositoryError {
    fn from(value: surrealdb::Error) -> Self {
        if value
            .message()
            .starts_with("Database index `tenant_slug` already contains ")
        {
            return Self::SlugConflict;
        }

        TenantRepositoryError::EngineError(value.into())
    }
}

#[derive(Debug, Clone, SurrealValue)]
pub struct SurrealTenant {
    pub id: TenantId,
    pub slug: TenantSlug,
    pub auth: SurrealAuthConfig,
    pub root_plugin_instance: Option<PluginInstanceId>,
}

#[derive(Debug, Clone, SurrealValue)]
pub enum SurrealAuthConfig {
    Disabled,
    Oidc(SurrealTenantOidcConfig),
}

#[derive(Debug, Clone, SurrealValue)]
pub struct SurrealTenantOidcConfig {
    pub issuer_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
    pub max_age_seconds: Option<u64>,
}

impl From<AuthConfig> for SurrealAuthConfig {
    fn from(value: AuthConfig) -> Self {
        match value {
            AuthConfig::Disabled => Self::Disabled,
            AuthConfig::Oidc(config) => Self::Oidc(SurrealTenantOidcConfig {
                issuer_url: config.issuer_url,
                client_id: config.client_id,
                client_secret: config.client_secret,
                redirect_uri: config.redirect_uri,
                max_age_seconds: config.max_age_seconds,
            }),
        }
    }
}

impl From<SurrealAuthConfig> for AuthConfig {
    fn from(value: SurrealAuthConfig) -> Self {
        match value {
            SurrealAuthConfig::Disabled => Self::Disabled,
            SurrealAuthConfig::Oidc(config) => Self::Oidc(TenantOidcConfig {
                issuer_url: config.issuer_url,
                client_id: config.client_id,
                client_secret: config.client_secret,
                redirect_uri: config.redirect_uri,
                max_age_seconds: config.max_age_seconds,
            }),
        }
    }
}

impl From<SurrealTenant> for Tenant {
    fn from(value: SurrealTenant) -> Self {
        Tenant {
            id: value.id,
            slug: value.slug,
            auth: value.auth.into(),
            root_plugin_instance: value.root_plugin_instance,
        }
    }
}

#[derive(Debug, Clone, SurrealValue)]
pub struct SurrealNewTenant {
    pub slug: TenantSlug,
    pub auth: SurrealAuthConfig,
}

#[derive(Debug, Clone, SurrealValue)]
struct SurrealAuthUpdate {
    auth: SurrealAuthConfig,
}

#[derive(Debug, SurrealValue)]
struct SurrealRootPluginInstanceUpdate {
    root_plugin_instance: Option<PluginInstanceId>,
}

pub struct SurrealTenantRepository {
    db: SurrealClientPool,
}

impl SurrealTenantRepository {
    pub fn new(db: SurrealClientPool) -> Self {
        Self { db }
    }

    pub async fn create(&self, tenant: NewTenant) -> Result<Tenant, TenantRepositoryError> {
        let new_tenant = SurrealNewTenant {
            slug: tenant.slug,
            auth: tenant.auth.into(),
        };

        let Some(new_tenant): Option<SurrealTenant> = self
            .db
            .client("sys_admin", "tenants")
            .await?
            .create("tenant")
            .content(new_tenant)
            .await?
        else {
            return Err(TenantRepositoryError::EngineError(anyhow!(
                "expected inserted object, received None"
            )));
        };

        Ok(new_tenant.into())
    }

    async fn get(&self, id: TenantId) -> Result<Option<Tenant>, TenantRepositoryError> {
        let record: Option<SurrealTenant> = self
            .db
            .client("sys_admin", "tenants")
            .await?
            .select(RecordId::from(id))
            .await?;

        Ok(record.map(Into::into))
    }

    async fn update_auth_config(
        &self,
        id: TenantId,
        auth: AuthConfig,
    ) -> Result<Tenant, TenantRepositoryError> {
        let auth = SurrealAuthUpdate { auth: auth.into() };

        let Some(tenant): Option<SurrealTenant> = self
            .db
            .client("sys_admin", "tenants")
            .await?
            .update(RecordId::from(id))
            .merge(auth)
            .await?
        else {
            return Err(TenantRepositoryError::EngineError(anyhow!(
                "expected updated object, received None"
            )));
        };

        Ok(tenant.into())
    }

    async fn set_root_plugin_instance(
        &self,
        id: TenantId,
        root_plugin_instance: Option<PluginInstanceId>,
    ) -> Result<Tenant, TenantRepositoryError> {
        let Some(tenant): Option<SurrealTenant> = self
            .db
            .client("sys_admin", "tenants")
            .await?
            .update(RecordId::from(id))
            .merge(SurrealRootPluginInstanceUpdate {
                root_plugin_instance,
            })
            .await?
        else {
            return Err(TenantRepositoryError::EngineError(anyhow!(
                "expected updated object, received None"
            )));
        };

        Ok(tenant.into())
    }

    async fn delete(&self, id: TenantId) -> Result<Option<Tenant>, TenantRepositoryError> {
        Ok(self
            .db
            .client("sys_admin", "tenants")
            .await?
            .delete(RecordId::from(id))
            .await?
            .map(|deleted: SurrealTenant| deleted.into()))
    }

    async fn get_by_slug(
        &self,
        slug: &TenantSlug,
    ) -> Result<Option<Tenant>, TenantRepositoryError> {
        let mut response = self
            .db
            .client("sys_admin", "tenants")
            .await?
            .query("SELECT * FROM tenant WHERE slug = $slug LIMIT 1")
            .bind(("slug", slug.clone()))
            .await?
            .check()?;
        let records: Vec<SurrealTenant> = response.take(0)?;

        Ok(records.into_iter().next().map(Into::into))
    }
}

#[async_trait]
impl TenantRepository for SurrealTenantRepository {
    async fn create(&self, tenant: NewTenant) -> Result<Tenant, TenantRepositoryError> {
        self.create(tenant).await
    }

    async fn get(&self, id: TenantId) -> Result<Option<Tenant>, TenantRepositoryError> {
        self.get(id).await
    }

    async fn get_by_slug(
        &self,
        slug: &TenantSlug,
    ) -> Result<Option<Tenant>, TenantRepositoryError> {
        self.get_by_slug(slug).await
    }

    async fn update_auth_config(
        &self,
        id: TenantId,
        auth: AuthConfig,
    ) -> Result<Tenant, TenantRepositoryError> {
        self.update_auth_config(id, auth).await
    }

    async fn set_root_plugin_instance(
        &self,
        id: TenantId,
        root_plugin_instance: Option<PluginInstanceId>,
    ) -> Result<Tenant, TenantRepositoryError> {
        self.set_root_plugin_instance(id, root_plugin_instance)
            .await
    }

    async fn delete(&self, id: TenantId) -> Result<Option<Tenant>, TenantRepositoryError> {
        self.delete(id).await
    }
}
