use std::fmt::Display;

use async_trait::async_trait;
use canopy_plugin_registry::PluginIdentity;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::tenant::TenantId;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OciArtifactRef {
    pub repository: String,
    pub path: String,
    pub digest: Option<String>,
    pub tag: Option<String>,
}

impl Display for OciArtifactRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_fmt(format_args!("{}/{}", self.repository, self.path))?;

        if let Some(ref tag) = self.tag {
            f.write_fmt(format_args!(":{}", tag))?;
        }

        if let Some(ref digest) = self.digest {
            f.write_fmt(format_args!("@{}", digest))?;
        }

        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginInstance {
    pub id: PluginInstanceId,
    pub identity: PluginIdentity,
    pub parent: Option<PluginInstanceId>,
    pub config: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewPluginInstance {
    pub plugin: PluginIdentity,
    pub parent: Option<PluginInstanceId>,
    pub config: serde_json::Value,
}

#[derive(Debug, thiserror::Error)]
pub enum PluginInstanceRepositoryError {
    #[error("plugin instance storage engine error: {0}")]
    EngineError(anyhow::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PluginInstanceId(Uuid);

impl From<Uuid> for PluginInstanceId {
    fn from(value: Uuid) -> Self {
        Self(value)
    }
}

impl From<PluginInstanceId> for Uuid {
    fn from(value: PluginInstanceId) -> Self {
        value.0
    }
}

impl std::str::FromStr for PluginInstanceId {
    type Err = uuid::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.parse::<Uuid>().map(Into::into)
    }
}

impl std::fmt::Display for PluginInstanceId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait PluginInstanceRepository: Send + Sync {
    async fn create(
        &self,
        tenant_id: TenantId,
        instance: NewPluginInstance,
    ) -> Result<PluginInstance, PluginInstanceRepositoryError>;

    async fn get(
        &self,
        tenant_id: TenantId,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginInstanceRepositoryError>;

    /// Deletes the instance and its descendants, returning the deleted instance.
    async fn delete(
        &self,
        tenant_id: TenantId,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginInstanceRepositoryError>;
}
