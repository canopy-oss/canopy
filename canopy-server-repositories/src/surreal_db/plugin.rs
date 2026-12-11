use async_trait::async_trait;
use canopy_plugin_registry::{PluginIdentity, PluginName, PluginVersion};
use chrono::{DateTime, Utc};
use surrealdb::types::{QueryError, RecordId, RecordIdKey, SurrealValue, array};

use crate::{
    plugin::{
        CollectionKey, CompositeKey, NewPluginInstance, Object, PluginInstance, PluginInstanceId,
        PluginRepository, PluginRepositoryError, PluginRepositoryTransaction, Put, Query, RangeKey,
    },
    surreal_db::{ClientQuery, SurrealClientPool, TransactionQuery},
    tenant::TenantId,
};

mod queries;

impl From<surrealdb::Error> for PluginRepositoryError {
    fn from(value: surrealdb::Error) -> Self {
        if matches!(value.query_details(), Some(QueryError::TransactionConflict)) {
            return Self::TransactionConflict;
        }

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

#[derive(Debug, Clone, SurrealValue)]
pub struct SurrealObject {
    pub collection_key: CollectionKey,
    pub range_key: Option<RangeKey>,
    pub revision: u64,
    pub created_at: DateTime<Utc>,
    pub updated_at: Option<DateTime<Utc>>,
    pub value: serde_json::Value,
}

impl From<SurrealObject> for Object {
    fn from(value: SurrealObject) -> Self {
        Self {
            key: CompositeKey {
                collection_key: value.collection_key,
                range_key: value.range_key,
            },
            revision: value.revision,
            created_at: value.created_at,
            updated_at: value.updated_at,
            value: value.value,
        }
    }
}

#[derive(Debug, Clone, SurrealValue)]
struct SurrealPut {
    plugin_instance: PluginInstanceId,
    collection_key: CollectionKey,
    range_key: Option<RangeKey>,
    value: serde_json::Value,
}

fn object_record_id(instance_id: PluginInstanceId, value: CompositeKey) -> RecordId {
    RecordId::new(
        "object",
        RecordIdKey::Array(array![
            instance_id.to_string(),
            value.collection_key.to_string(),
            value.range_key.map(|v| v.to_string())
        ]),
    )
}

pub struct SurrealPluginRepository {
    db: SurrealClientPool,
}

impl SurrealPluginRepository {
    pub fn new(db: SurrealClientPool) -> Self {
        Self { db }
    }

    async fn get_db(&self, tenant_id: TenantId) -> Result<ClientQuery, PluginRepositoryError> {
        self.db
            .client(&tenant_id.to_string(), "app")
            .await
            .map_err(Into::into)
    }

    async fn get_transaction(
        &self,
        tenant_id: TenantId,
    ) -> Result<TransactionQuery, PluginRepositoryError> {
        self.db
            .transaction(&tenant_id.to_string(), "app")
            .await
            .map_err(Into::into)
    }
}

#[async_trait]
impl PluginRepository for SurrealPluginRepository {
    async fn create_instance(
        &self,
        tenant_id: TenantId,
        instance: NewPluginInstance,
    ) -> Result<PluginInstance, PluginRepositoryError> {
        queries::create_instance(&self.get_db(tenant_id).await?, instance).await
    }

    async fn get_instance(
        &self,
        tenant_id: TenantId,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRepositoryError> {
        queries::get_instance(&self.get_db(tenant_id).await?, id).await
    }

    async fn delete_instance(
        &self,
        tenant_id: TenantId,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRepositoryError> {
        queries::delete_instance(&self.get_db(tenant_id).await?, id).await
    }

    async fn put_object(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        object: Put,
    ) -> Result<Object, PluginRepositoryError> {
        queries::put_object(&self.get_db(tenant_id).await?, instance_id, object).await
    }

    async fn get_object(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        key: CompositeKey,
    ) -> Result<Option<Object>, PluginRepositoryError> {
        queries::get_object(&self.get_db(tenant_id).await?, instance_id, key).await
    }

    async fn query_objects(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        query: Query,
    ) -> Result<Vec<Object>, PluginRepositoryError> {
        queries::query_objects(&self.get_db(tenant_id).await?, instance_id, query).await
    }

    async fn delete_object(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        key: CompositeKey,
    ) -> Result<Option<Object>, PluginRepositoryError> {
        queries::delete_object(&self.get_db(tenant_id).await?, instance_id, key).await
    }

    async fn begin_transaction(
        &self,
        tenant_id: TenantId,
    ) -> Result<Box<dyn PluginRepositoryTransaction>, PluginRepositoryError> {
        self.get_transaction(tenant_id).await.map(|query| {
            Box::new(SurrealPluginTransaction { query }) as Box<dyn PluginRepositoryTransaction>
        })
    }
}

pub struct SurrealPluginTransaction {
    query: TransactionQuery,
}

#[async_trait]
impl PluginRepositoryTransaction for SurrealPluginTransaction {
    async fn create_instance(
        &self,
        instance: NewPluginInstance,
    ) -> Result<PluginInstance, PluginRepositoryError> {
        queries::create_instance(&self.query, instance).await
    }

    async fn get_instance(
        &self,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRepositoryError> {
        queries::get_instance(&self.query, id).await
    }

    async fn delete_instance(
        &self,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRepositoryError> {
        queries::delete_instance(&self.query, id).await
    }

    async fn put_object(
        &self,
        instance_id: PluginInstanceId,
        object: Put,
    ) -> Result<Object, PluginRepositoryError> {
        queries::put_object(&self.query, instance_id, object).await
    }

    async fn get_object(
        &self,
        instance_id: PluginInstanceId,
        key: CompositeKey,
    ) -> Result<Option<Object>, PluginRepositoryError> {
        queries::get_object(&self.query, instance_id, key).await
    }

    async fn query_objects(
        &self,
        instance_id: PluginInstanceId,
        query: Query,
    ) -> Result<Vec<Object>, PluginRepositoryError> {
        queries::query_objects(&self.query, instance_id, query).await
    }

    async fn delete_object(
        &self,
        instance_id: PluginInstanceId,
        key: CompositeKey,
    ) -> Result<Option<Object>, PluginRepositoryError> {
        queries::delete_object(&self.query, instance_id, key).await
    }

    async fn commit(self: Box<Self>) -> Result<(), PluginRepositoryError> {
        self.query.commit().await?;

        Ok(())
    }

    async fn cancel(self: Box<Self>) -> Result<(), PluginRepositoryError> {
        self.query.cancel().await?;

        Ok(())
    }
}

#[cfg(test)]
mod tests;
