use std::ops::Bound::{Excluded, Included, Unbounded};

use anyhow::anyhow;
use async_trait::async_trait;
use chrono::Utc;
use futures::{StreamExt, TryStreamExt};
use surrealdb::{
    Notification, Surreal,
    engine::remote::ws::{Client, Ws, Wss},
    types::{Range, RecordId, RecordIdKey, RecordIdKeyRange, SurrealValue, Value, array},
};

use crate::object_store::{
    Action, CompositeKey, Modification, Object, ObjectRepository, ObjectRepositoryError, Put,
    Query, Subscription,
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
    db: Surreal<Client>,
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
    pub async fn connect(db: Surreal<Client>) -> Result<Self, surrealdb::Error> {
        db.query(include_str!("./surreal_db/init.surql"))
            .await?
            .check()?;

        Ok(Self { db })
    }

    /// Connects to a remote SurrealDB server over WebSocket, selects the
    /// namespace and database, and prepares the object schema.
    ///
    /// `url` may be a bare `host:port` or a full `ws://host:port` — the
    /// surrealdb `Ws` endpoint prepends the scheme itself, so any scheme is
    /// stripped here first.
    pub async fn connect_url(url: &str, namespace: &str, database: &str) -> anyhow::Result<Self> {
        let db: Surreal<Client> = if let Some(endpoint) = url.strip_prefix("wss://") {
            Surreal::new::<Wss>(endpoint).await?
        } else {
            // `Ws` endpoints take a bare `host:port` (the crate prepends the
            // scheme); accept a `ws://` prefix too for convenience.
            let endpoint = url.strip_prefix("ws://").unwrap_or(url);
            Surreal::new::<Ws>(endpoint).await?
        };
        db.use_ns(namespace).use_db(database).await?;
        Ok(Self::connect(db).await?)
    }

    async fn put(&self, object: Put) -> Result<Object, ObjectRepositoryError> {
        let put = SurrealPut {
            collection_key: object.key.collection_key.to_string(),
            range_key: object.key.range_key.as_ref().map(|k| k.to_string()),
            value: object.value,
        };

        let Some(new_object): Option<SurrealObject> = self
            .db
            .create(RecordId::from(object.key))
            .content(put)
            .await?
        else {
            return Err(ObjectRepositoryError::EngineError(anyhow!(
                "expected inserted object, received None"
            )));
        };

        Ok(new_object.into())
    }

    async fn get(&self, key: CompositeKey) -> Result<Option<Object>, ObjectRepositoryError> {
        let record: Option<SurrealObject> = self.db.select(RecordId::from(key)).await?;
        Ok(record.map(Into::into))
    }

    async fn query(&self, query: Query) -> Result<Vec<Object>, ObjectRepositoryError> {
        let builder = self.db.select("object").range(range_value(&query));

        let records: Vec<SurrealObject> = builder.await?;

        Ok(records.into_iter().map(Into::into).collect())
    }

    async fn live_query(&self, query: Query) -> Result<Subscription<'_>, ObjectRepositoryError> {
        let builder = self.db.select("object").range(range_value(&query));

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

    async fn delete(&self, key: CompositeKey) -> Result<Option<Object>, ObjectRepositoryError> {
        Ok(self
            .db
            .delete(RecordId::from(key))
            .await?
            .map(|deleted: SurrealObject| deleted.into()))
    }
}

#[async_trait]
impl ObjectRepository for SurrealObjectRepository {
    async fn put(&self, object: Put) -> Result<Object, ObjectRepositoryError> {
        self.put(object).await
    }

    async fn get(&self, key: CompositeKey) -> Result<Option<Object>, ObjectRepositoryError> {
        self.get(key).await
    }

    async fn query(&self, query: Query) -> Result<Vec<Object>, ObjectRepositoryError> {
        self.query(query).await
    }

    async fn live_query(&self, query: Query) -> Result<Subscription<'_>, ObjectRepositoryError> {
        self.live_query(query).await
    }

    async fn delete(&self, key: CompositeKey) -> Result<Option<Object>, ObjectRepositoryError> {
        self.delete(key).await
    }
}
