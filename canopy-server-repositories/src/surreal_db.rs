use std::fmt::Display;

use anyhow::anyhow;
use async_trait::async_trait;
use chrono::Utc;
use futures::{StreamExt, TryStreamExt};
use surrealdb::{
    Notification, Surreal,
    engine::remote::ws::Client,
    opt::PatchOp,
    types::{RecordIdKey, RecordIdKeyRange, SurrealValue, Value},
};

use crate::object_store::{
    Action, Modification, NewObject, Object, ObjectContent, ObjectKey, ObjectRepository,
    ObjectRepositoryError, ObjectScope, Subscription,
};

impl Display for ObjectScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_fmt(format_args!("{}:{}", self.room_id, self.collection_id))
    }
}

impl From<surrealdb::Error> for ObjectRepositoryError {
    fn from(value: surrealdb::Error) -> Self {
        ObjectRepositoryError::EngineError(value.into())
    }
}

#[derive(Debug, Clone, SurrealValue)]
pub struct SurrealNewObject {
    pub object_id: uuid::Uuid,
    #[surreal(flatten)]
    pub content: SurrealObjectContent,
}

impl From<NewObject> for SurrealNewObject {
    fn from(value: NewObject) -> Self {
        Self {
            object_id: value.object_id,
            content: value.content.into(),
        }
    }
}

#[derive(Debug, Clone, SurrealValue)]
pub struct SurrealObjectScope {
    pub room_id: uuid::Uuid,
    pub collection_id: uuid::Uuid,
}

impl From<ObjectScope> for SurrealObjectScope {
    fn from(value: ObjectScope) -> Self {
        Self {
            room_id: value.room_id,
            collection_id: value.collection_id,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SurrealObjectKey {
    pub scope: SurrealObjectScope,
    pub object_id: uuid::Uuid,
}

impl From<ObjectKey> for SurrealObjectKey {
    fn from(value: ObjectKey) -> Self {
        Self {
            scope: value.scope.into(),
            object_id: value.object_id,
        }
    }
}

#[derive(Debug, Clone, SurrealValue)]
pub struct SurrealObjectContent {
    pub author: uuid::Uuid,
    pub value: serde_json::Value,
}

impl From<ObjectContent> for SurrealObjectContent {
    fn from(value: ObjectContent) -> Self {
        Self {
            author: value.author,
            value: value.value,
        }
    }
}

impl From<SurrealObjectContent> for ObjectContent {
    fn from(value: SurrealObjectContent) -> Self {
        Self {
            author: value.author,
            value: value.value,
        }
    }
}

#[derive(Debug, Clone, SurrealValue)]
pub struct SurrealObject {
    pub object_id: uuid::Uuid,
    pub created_at: chrono::DateTime<Utc>,
    pub updated_at: Option<chrono::DateTime<Utc>>,
    #[surreal(flatten)]
    pub content: SurrealObjectContent,
}

impl From<Object> for SurrealObject {
    fn from(value: Object) -> Self {
        Self {
            object_id: value.object_id,
            created_at: value.created_at,
            updated_at: value.updated_at,
            content: value.content.into(),
        }
    }
}

impl From<SurrealObject> for Object {
    fn from(value: SurrealObject) -> Self {
        Self {
            object_id: value.object_id,
            created_at: value.created_at,
            updated_at: value.updated_at,
            content: value.content.into(),
        }
    }
}

pub struct SurrealObjectRepository {
    db: Surreal<Client>,
}

impl SurrealObjectRepository {
    pub async fn connect(db: Surreal<Client>) -> Result<Self, surrealdb::Error> {
        db.query(include_str!("./surreal_db/init.surql"))
            .await?
            .check()?;

        Ok(Self { db })
    }

    pub async fn store_object(
        &self,
        scope: ObjectScope,
        object: NewObject,
    ) -> Result<Object, ObjectRepositoryError> {
        let scope: SurrealObjectScope = scope.into();

        let key = SurrealObjectKey {
            scope,
            object_id: object.object_id,
        };

        let object: SurrealNewObject = object.into();

        let new_object: SurrealObject = self
            .db
            .create(("objects", key))
            .content(object)
            .await?
            .ok_or_else(|| {
                ObjectRepositoryError::EngineError(anyhow!(
                    "expected object creation, received None"
                ))
            })?;

        Ok(new_object.into())
    }

    pub async fn edit_object(
        &self,
        key: ObjectKey,
        content: ObjectContent,
    ) -> Result<Object, ObjectRepositoryError> {
        let key: SurrealObjectKey = key.into();
        let content: SurrealObjectContent = content.into();

        let updated_object: SurrealObject = self
            .db
            .update(("objects", key))
            .patch(PatchOp::replace("/author", content.author))
            .patch(PatchOp::replace("/value", content.value))
            .await?
            .ok_or_else(|| {
                ObjectRepositoryError::EngineError(anyhow!("expected object patch, received None"))
            })?;

        Ok(updated_object.into())
    }

    pub async fn fetch_objects(
        &self,
        scope: ObjectScope,
    ) -> Result<Vec<Object>, ObjectRepositoryError> {
        let scope: SurrealObjectScope = scope.into();

        let objects: Vec<SurrealObject> = self
            .db
            .select("objects")
            .range(scope)
            .await
            .map_err(ObjectRepositoryError::from)?;

        Ok(objects.into_iter().map(Into::into).collect())
    }

    pub async fn stream_objects(
        &self,
        scope: ObjectScope,
    ) -> Result<Subscription<'_>, ObjectRepositoryError> {
        let scope: SurrealObjectScope = scope.into();

        let internal_stream = self
            .db
            .select("objects")
            .range(scope)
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
}

impl From<SurrealObjectScope> for RecordIdKeyRange {
    fn from(value: SurrealObjectScope) -> Self {
        let start = RecordIdKey::Array(surrealdb::types::Array::from(vec![
            value.room_id.into_value(),
            value.collection_id.into_value(),
            surrealdb::types::Value::None,
        ]));

        let end = RecordIdKey::Array(surrealdb::types::Array::from(vec![
            value.room_id.into_value(),
            value.collection_id.into_value(),
            surrealdb::types::Value::Range(surrealdb::types::Range::unbounded().into()),
        ]));

        (start..=end).into()
    }
}

impl From<SurrealObjectKey> for RecordIdKey {
    fn from(value: SurrealObjectKey) -> Self {
        RecordIdKey::Array(surrealdb::types::Array::from(vec![
            value.scope.room_id.into_value(),
            value.scope.collection_id.into_value(),
            value.object_id.into_value(),
        ]))
    }
}

#[async_trait]
impl ObjectRepository for SurrealObjectRepository {
    async fn store_object(
        &self,
        scope: ObjectScope,
        object: NewObject,
    ) -> Result<Object, ObjectRepositoryError> {
        SurrealObjectRepository::store_object(self, scope, object).await
    }

    async fn fetch_objects(
        &self,
        scope: ObjectScope,
    ) -> Result<Vec<Object>, ObjectRepositoryError> {
        SurrealObjectRepository::fetch_objects(self, scope).await
    }

    async fn stream_objects(
        &self,
        scope: ObjectScope,
    ) -> Result<Subscription<'_>, ObjectRepositoryError> {
        SurrealObjectRepository::stream_objects(self, scope).await
    }

    async fn edit_object(
        &self,
        key: ObjectKey,
        content: ObjectContent,
    ) -> Result<Object, ObjectRepositoryError> {
        SurrealObjectRepository::edit_object(self, key, content).await
    }
}
