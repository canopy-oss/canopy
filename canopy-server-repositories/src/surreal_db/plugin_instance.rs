use anyhow::anyhow;
use async_trait::async_trait;
use canopy_plugin_registry::{PluginIdentity, PluginName, PluginVersion};
use chrono::{DateTime, Utc};
use surrealdb::types::{RecordId, SurrealValue};

use crate::{
    plugin_instance::{
        NewPluginInstance, PluginInstance, PluginInstanceId, PluginInstanceRepository,
        PluginInstanceRepositoryError,
    },
    surreal_db::SurrealClientPool,
    tenant::TenantId,
};

impl From<surrealdb::Error> for PluginInstanceRepositoryError {
    fn from(value: surrealdb::Error) -> Self {
        Self::EngineError(value.into())
    }
}

#[derive(Debug, Clone, SurrealValue)]
pub struct SurrealPluginInstance {
    pub id: PluginInstanceId,
    pub name: String,
    pub version: String,
    pub parent: Option<PluginInstanceId>,
    pub config: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<SurrealPluginInstance> for PluginInstance {
    fn from(value: SurrealPluginInstance) -> Self {
        Self {
            id: value.id,
            identity: PluginIdentity {
                name: PluginName::new_unchecked(value.name),
                version: PluginVersion::new_unchecked(value.version),
            },
            parent: value.parent,
            config: value.config,
            created_at: value.created_at,
            updated_at: value.updated_at,
        }
    }
}

#[derive(Debug, Clone, SurrealValue)]
struct SurrealNewPluginInstance {
    name: String,
    version: String,
    parent: Option<PluginInstanceId>,
    config: serde_json::Value,
}

pub struct SurrealPluginInstanceRepository {
    db: SurrealClientPool,
}

impl SurrealPluginInstanceRepository {
    pub fn new(db: SurrealClientPool) -> Self {
        Self { db }
    }

    async fn create(
        &self,
        tenant_id: TenantId,
        instance: NewPluginInstance,
    ) -> Result<PluginInstance, PluginInstanceRepositoryError> {
        let content = SurrealNewPluginInstance {
            name: instance.plugin.name.to_string(),
            version: instance.plugin.version.to_string(),
            parent: instance.parent,
            config: instance.config,
        };

        let stored: Option<SurrealPluginInstance> = self
            .db
            .client(&tenant_id.to_string(), "app")
            .await?
            .create("plugin_instance")
            .content(content)
            .await?;

        Ok(stored
            .ok_or_else(|| {
                PluginInstanceRepositoryError::EngineError(anyhow!(
                    "expected inserted plugin instance, received None"
                ))
            })?
            .into())
    }

    async fn get(
        &self,
        tenant_id: TenantId,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginInstanceRepositoryError> {
        let stored: Option<SurrealPluginInstance> = self
            .db
            .client(&tenant_id.to_string(), "app")
            .await?
            .select(RecordId::from(id))
            .await?;

        Ok(stored.map(Into::into))
    }

    async fn delete(
        &self,
        tenant_id: TenantId,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginInstanceRepositoryError> {
        let stored: Option<SurrealPluginInstance> = self
            .db
            .client(&tenant_id.to_string(), "app")
            .await?
            .delete(RecordId::from(id))
            .await?;

        Ok(stored.map(Into::into))
    }
}

#[async_trait]
impl PluginInstanceRepository for SurrealPluginInstanceRepository {
    async fn create(
        &self,
        tenant_id: TenantId,
        instance: NewPluginInstance,
    ) -> Result<PluginInstance, PluginInstanceRepositoryError> {
        self.create(tenant_id, instance).await
    }

    async fn get(
        &self,
        tenant_id: TenantId,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginInstanceRepositoryError> {
        self.get(tenant_id, id).await
    }

    async fn delete(
        &self,
        tenant_id: TenantId,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginInstanceRepositoryError> {
        self.delete(tenant_id, id).await
    }
}

#[cfg(test)]
mod tests;
