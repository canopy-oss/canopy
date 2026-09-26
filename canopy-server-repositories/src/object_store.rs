use async_trait::async_trait;
use chrono::Utc;
use futures::{Stream, stream::BoxStream};

#[derive(Debug, Clone)]
pub struct ObjectScope {
    pub room_id: uuid::Uuid,
    pub collection_id: uuid::Uuid,
}

#[derive(Debug, Clone)]
pub struct ObjectKey {
    pub scope: ObjectScope,
    pub object_id: uuid::Uuid,
}

#[derive(Debug, Clone)]
pub struct NewObject {
    pub object_id: uuid::Uuid,
    pub content: ObjectContent,
}

impl NewObject {
    pub fn new(content: ObjectContent) -> Self {
        Self {
            object_id: uuid::Uuid::now_v7(),
            content,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ObjectContent {
    pub author: uuid::Uuid,
    pub value: serde_json::Value,
}

#[derive(Debug, Clone)]
pub struct Object {
    pub object_id: uuid::Uuid,
    pub created_at: chrono::DateTime<Utc>,
    pub updated_at: Option<chrono::DateTime<Utc>>,
    pub content: ObjectContent,
}

pub enum Action {
    Add,
    Modify,
    Remove,
}

pub struct Modification {
    pub action: Action,
    pub object: Object,
}

pub struct Subscription<'a> {
    internal_stream: BoxStream<'a, Result<Modification, ObjectRepositoryError>>,
}

impl<'a> From<BoxStream<'a, Result<Modification, ObjectRepositoryError>>> for Subscription<'a> {
    fn from(value: BoxStream<'a, Result<Modification, ObjectRepositoryError>>) -> Self {
        Self {
            internal_stream: value,
        }
    }
}

impl<'a> Stream for Subscription<'a> {
    type Item = Result<Modification, ObjectRepositoryError>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.internal_stream.as_mut().poll_next(cx)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ObjectRepositoryError {
    #[error("object storage engine error: {0}")]
    EngineError(anyhow::Error),
}

#[async_trait]
pub trait ObjectRepository {
    async fn store_object(
        &self,
        scope: ObjectScope,
        object: NewObject,
    ) -> Result<Object, ObjectRepositoryError>;

    async fn fetch_objects(&self, scope: ObjectScope)
    -> Result<Vec<Object>, ObjectRepositoryError>;

    async fn stream_objects(
        &self,
        scope: ObjectScope,
    ) -> Result<Subscription<'_>, ObjectRepositoryError>;

    async fn edit_object(
        &self,
        key: ObjectKey,
        content: ObjectContent,
    ) -> Result<Object, ObjectRepositoryError>;
}
