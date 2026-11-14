use std::ops::Bound::{Excluded, Included, Unbounded};

use anyhow::anyhow;
use async_trait::async_trait;
use chrono::Utc;
use futures::{StreamExt, TryStreamExt};
use surrealdb::{
    Notification,
    types::{Range, RecordId, RecordIdKey, RecordIdKeyRange, SurrealValue, Value, array},
};

use crate::{
    object_store::{
        Action, CompositeKey, Modification, Object, ObjectRepository, ObjectRepositoryError, Put,
        Query, Subscription,
    },
    surreal_db::SurrealClientPool,
};

impl From<surrealdb::Error> for ObjectRepositoryError {
    fn from(value: surrealdb::Error) -> Self {
        ObjectRepositoryError::EngineError(value.into())
    }
}

#[derive(Debug, Clone, SurrealValue)]
pub struct SurrealObject {
    pub collection_key: String,
    pub range_key: Option<String>,
    pub revision: u64,
    pub created_at: chrono::DateTime<Utc>,
    pub updated_at: Option<chrono::DateTime<Utc>>,
    pub value: serde_json::Value,
}

impl From<SurrealObject> for Object {
    fn from(value: SurrealObject) -> Self {
        Self {
            key: CompositeKey {
                collection_key: value.collection_key.into(),
                range_key: value.range_key.map(Into::into),
            },
            revision: value.revision,
            created_at: value.created_at,
            updated_at: value.updated_at,
            value: value.value,
        }
    }
}

#[derive(Debug, Clone, SurrealValue)]
pub struct SurrealPut {
    pub collection_key: String,
    pub range_key: Option<String>,
    pub value: serde_json::Value,
}

pub struct SurrealObjectRepository {
    db: SurrealClientPool,
}

impl From<CompositeKey> for RecordId {
    fn from(value: CompositeKey) -> Self {
        RecordId::new(
            "object",
            RecordIdKey::Array(array![
                value.collection_key.to_string(),
                value.range_key.map(|v| v.to_string())
            ]),
        )
    }
}

/// Builds a record-ID range pinned to this collection's partition.
///
/// Records are stored as `[collection_key, range_key]` (with `NONE` when there
/// is no range key).
fn range_value(query: &Query) -> RecordIdKeyRange {
    let (start, end) = match query.range.as_ref() {
        Some(range) => (range.start.as_ref(), range.end.as_ref()),
        None => (None, None),
    };

    let collection_key = query.collection_key.to_string();

    let start = match start {
        Some(start) => Included(RecordIdKey::Array(array![
            collection_key.clone(),
            start.to_string()
        ])),
        None => Included(RecordIdKey::Array(array![
            collection_key.clone(),
            Value::None
        ])),
    };

    let end = match end {
        Some(end) => Excluded(RecordIdKey::Array(array![
            collection_key.clone(),
            end.to_string()
        ])),
        None => Included(RecordIdKey::Array(array![
            collection_key,
            Value::Range(Box::new(Range {
                start: Unbounded,
                end: Unbounded,
            }))
        ])),
    };

    RecordIdKeyRange { start, end }
}

impl SurrealObjectRepository {
    pub fn new(db: SurrealClientPool) -> Self {
        Self { db }
    }

    async fn put(&self, tenant_id: &str, object: Put) -> Result<Object, ObjectRepositoryError> {
        let put = SurrealPut {
            collection_key: object.key.collection_key.to_string(),
            range_key: object.key.range_key.as_ref().map(|k| k.to_string()),
            value: object.value,
        };

        let Some(new_object): Option<SurrealObject> = self
            .db
            .client(tenant_id, "app")
            .await?
            .upsert(RecordId::from(object.key))
            .merge(put)
            .await?
        else {
            return Err(ObjectRepositoryError::EngineError(anyhow!(
                "expected inserted object, received None"
            )));
        };

        Ok(new_object.into())
    }

    async fn get(
        &self,
        tenant_id: &str,
        key: CompositeKey,
    ) -> Result<Option<Object>, ObjectRepositoryError> {
        let record: Option<SurrealObject> = self
            .db
            .client(tenant_id, "app")
            .await?
            .select(RecordId::from(key))
            .await?;
        Ok(record.map(Into::into))
    }

    async fn query(
        &self,
        tenant_id: &str,
        query: Query,
    ) -> Result<Vec<Object>, ObjectRepositoryError> {
        let db_client = self.db.client(tenant_id, "app").await?;

        let statement = match query.direction {
            crate::object_store::Direction::Asc => {
                "SELECT * FROM object WHERE collection_key = $collection AND ($start = NONE OR range_key >= $start) AND ($end = NONE OR range_key < $end) ORDER BY range_key ASC LIMIT $limit"
            }
            crate::object_store::Direction::Desc => {
                "SELECT * FROM object WHERE collection_key = $collection AND ($start = NONE OR range_key >= $start) AND ($end = NONE OR range_key < $end) ORDER BY range_key DESC LIMIT $limit"
            }
        };

        let (start, end) = query
            .range
            .map(|range| (range.start, range.end))
            .unwrap_or_default();

        let mut response = db_client
            .query(statement)
            .bind(("collection", query.collection_key.to_string()))
            .bind(("start", start.map(|key| key.to_string())))
            .bind(("end", end.map(|key| key.to_string())))
            .bind(("limit", query.limit))
            .await?
            .check()?;

        let records: Vec<SurrealObject> = response.take(0)?;

        Ok(records.into_iter().map(Into::into).collect())
    }

    async fn live_query(
        &self,
        tenant_id: &str,
        query: Query,
    ) -> Result<Subscription<'_>, ObjectRepositoryError> {
        let db_client = self.db.client(tenant_id, "app").await?;

        let builder = db_client.select("object").range(range_value(&query));

        let internal_stream = builder
            .live()
            .await?
            .try_filter_map(|notification: Notification<SurrealObject>| async move {
                Ok(match notification.action {
                    surrealdb::types::Action::Create => Some(Action::Add),
                    surrealdb::types::Action::Update => Some(Action::Modify),
                    surrealdb::types::Action::Delete => Some(Action::Remove),
                    surrealdb::types::Action::Killed => None,
                    surrealdb::types::Action::Error => None,
                }
                .map(|a| Modification {
                    action: a,
                    object: notification.data.into(),
                }))
            })
            .map_err(Into::into)
            .boxed();

        Ok(Subscription::from(internal_stream))
    }

    async fn delete(
        &self,
        tenant_id: &str,
        key: CompositeKey,
    ) -> Result<Option<Object>, ObjectRepositoryError> {
        Ok(self
            .db
            .client(tenant_id, "app")
            .await?
            .delete(RecordId::from(key))
            .await?
            .map(|deleted: SurrealObject| deleted.into()))
    }
}

#[async_trait]
impl ObjectRepository for SurrealObjectRepository {
    async fn put(&self, tenant_id: &str, object: Put) -> Result<Object, ObjectRepositoryError> {
        self.put(tenant_id, object).await
    }

    async fn get(
        &self,
        tenant_id: &str,
        key: CompositeKey,
    ) -> Result<Option<Object>, ObjectRepositoryError> {
        self.get(tenant_id, key).await
    }

    async fn query(
        &self,
        tenant_id: &str,
        query: Query,
    ) -> Result<Vec<Object>, ObjectRepositoryError> {
        self.query(tenant_id, query).await
    }

    async fn live_query(
        &self,
        tenant_id: &str,
        query: Query,
    ) -> Result<Subscription<'_>, ObjectRepositoryError> {
        self.live_query(tenant_id, query).await
    }

    async fn delete(
        &self,
        tenant_id: &str,
        key: CompositeKey,
    ) -> Result<Option<Object>, ObjectRepositoryError> {
        self.delete(tenant_id, key).await
    }
}
