use std::fmt::Display;

use async_trait::async_trait;
use chrono::Utc;
use futures::{Stream, stream::BoxStream};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key(Vec<String>);

impl From<String> for Key {
    fn from(value: String) -> Self {
        Key(value.split(":").map(ToString::to_string).collect())
    }
}

impl Key {
    pub fn new(value: String) -> Self {
        Self(vec![value])
    }

    pub fn push(mut self, value: String) -> Self {
        self.0.push(value);
        self
    }

    pub fn prepend(mut self, value: String) -> Self {
        self.0.insert(0, value);

        self
    }

    pub fn strip_prefix(mut self, prefix: &str) -> Option<Self> {
        if self.0.len() < 2 || self.0[0] != prefix {
            return None;
        }

        self.0.remove(0);

        Some(self)
    }
}

impl Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.join(":"))
    }
}

#[derive(Debug, Clone)]
pub struct CompositeKey {
    pub collection_key: Key,
    pub range_key: Option<Key>,
}

#[derive(Debug, Clone)]
pub struct Object {
    pub key: CompositeKey,
    pub revision: u64,
    pub created_at: chrono::DateTime<Utc>,
    pub updated_at: Option<chrono::DateTime<Utc>>,
    pub value: serde_json::Value,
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

pub struct Put {
    pub key: CompositeKey,
    pub value: serde_json::Value,
}

pub struct RangeFilter {
    pub start: Option<Key>,
    pub end: Option<Key>,
}

pub enum Direction {
    Asc,
    Desc,
}

pub struct Query {
    pub collection_key: Key,
    pub range: Option<RangeFilter>,
    pub limit: usize,
    pub direction: Direction,
}

#[async_trait]
pub trait ObjectRepository {
    async fn put(&self, tenant_id: &str, object: Put) -> Result<Object, ObjectRepositoryError>;

    async fn get(
        &self,
        tenant_id: &str,
        key: CompositeKey,
    ) -> Result<Option<Object>, ObjectRepositoryError>;

    async fn query(
        &self,
        tenant_id: &str,
        query: Query,
    ) -> Result<Vec<Object>, ObjectRepositoryError>;

    async fn live_query(
        &self,
        tenant_id: &str,
        query: Query,
    ) -> Result<Subscription<'_>, ObjectRepositoryError>;

    async fn delete(
        &self,
        tenant_id: &str,
        key: CompositeKey,
    ) -> Result<Option<Object>, ObjectRepositoryError>;

    // TODO: Index
}
