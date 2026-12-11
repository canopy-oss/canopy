use std::fmt::Display;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

pub use canopy_protocol::{
    CollectionKey, CompositeKey, Direction, NewPluginInstance, ObjectQuery as Query,
    PluginIdentity, PluginInstance, PluginInstanceId, PluginName, PluginVersion, RangeFilter,
    RangeKey, StorageKeyError, StoredObject,
};

pub type Object = StoredObject<serde_json::Value>;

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

pub struct Put {
    pub key: CompositeKey,
    pub value: serde_json::Value,
}

#[derive(Debug, thiserror::Error)]
pub enum PluginRepositoryError {
    #[error("plugin transaction conflicted")]
    TransactionConflict,
    #[error("plugin storage engine error: {0}")]
    EngineError(#[source] anyhow::Error),
}

#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait PluginRepository: Send + Sync {
    async fn create_instance(
        &self,
        tenant_id: TenantId,
        instance: NewPluginInstance,
    ) -> Result<PluginInstance, PluginRepositoryError>;

    async fn get_instance(
        &self,
        tenant_id: TenantId,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRepositoryError>;

    /// Deletes the instance and its descendants, returning the deleted instance.
    async fn delete_instance(
        &self,
        tenant_id: TenantId,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRepositoryError>;

    async fn put_object(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        object: Put,
    ) -> Result<Object, PluginRepositoryError>;

    async fn get_object(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        key: CompositeKey,
    ) -> Result<Option<Object>, PluginRepositoryError>;

    async fn query_objects(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        query: Query,
    ) -> Result<Vec<Object>, PluginRepositoryError>;

    async fn delete_object(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        key: CompositeKey,
    ) -> Result<Option<Object>, PluginRepositoryError>;

    async fn begin_transaction(
        &self,
        tenant_id: TenantId,
    ) -> Result<Box<dyn PluginRepositoryTransaction>, PluginRepositoryError>;
}

/// Interactive transaction scoped to a single tenant's plugin instances and objects.
#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait PluginRepositoryTransaction: Send + Sync {
    async fn create_instance(
        &self,
        instance: NewPluginInstance,
    ) -> Result<PluginInstance, PluginRepositoryError>;

    async fn get_instance(
        &self,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRepositoryError>;

    /// Deletes the instance and its descendants, returning the deleted instance.
    async fn delete_instance(
        &self,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRepositoryError>;

    async fn put_object(
        &self,
        instance_id: PluginInstanceId,
        object: Put,
    ) -> Result<Object, PluginRepositoryError>;

    async fn get_object(
        &self,
        instance_id: PluginInstanceId,
        key: CompositeKey,
    ) -> Result<Option<Object>, PluginRepositoryError>;

    async fn query_objects(
        &self,
        instance_id: PluginInstanceId,
        query: Query,
    ) -> Result<Vec<Object>, PluginRepositoryError>;

    async fn delete_object(
        &self,
        instance_id: PluginInstanceId,
        key: CompositeKey,
    ) -> Result<Option<Object>, PluginRepositoryError>;

    /// Commit the transaction.
    async fn commit(self: Box<Self>) -> Result<(), PluginRepositoryError>;

    /// Cancel the transaction.
    async fn cancel(self: Box<Self>) -> Result<(), PluginRepositoryError>;
}
