//! Storage port trait and domain records for LiveObjects, updates, and snapshots.

use std::num::NonZeroU16;

use async_trait::async_trait;
pub use canopy_protocol::{
    LiveObjectId, LiveObjectKind, LiveObjectName, PluginInstanceId, TenantId, UserId,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Stored metadata for a LiveObject.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveObjectRecord {
    pub id: LiveObjectId,
    pub plugin_instance_id: PluginInstanceId,
    pub name: Option<LiveObjectName>,
    pub kind: LiveObjectKind,
    pub snapshot_seq: u64,
    pub latest_seq: u64,
    pub byte_size: u64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub created_by: UserId,
    pub updated_by: UserId,
}

/// Parameters for creating a new LiveObject.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewLiveObject {
    pub plugin_instance_id: PluginInstanceId,
    pub name: Option<LiveObjectName>,
    pub kind: LiveObjectKind,
    pub initial_bytes: Option<Vec<u8>>,
}

/// Parameters for fetching or creating a named LiveObject.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewNamedLiveObject {
    pub plugin_instance_id: PluginInstanceId,
    pub name: LiveObjectName,
    pub kind: LiveObjectKind,
    pub initial_bytes: Option<Vec<u8>>,
}

/// Exclusive pagination cursor ordered by creation time and LiveObject ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveObjectCursor {
    pub created_at: DateTime<Utc>,
    pub id: LiveObjectId,
}

impl From<&LiveObjectRecord> for LiveObjectCursor {
    fn from(record: &LiveObjectRecord) -> Self {
        Self {
            created_at: record.created_at,
            id: record.id,
        }
    }
}

/// Filter and pagination options for listing LiveObjects owned by a plugin instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveObjectQuery {
    pub kind: Option<LiveObjectKind>,
    pub after: Option<LiveObjectCursor>,
    pub limit: NonZeroU16,
}

/// One page of LiveObject records and its next pagination cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveObjectPage {
    pub objects: Vec<LiveObjectRecord>,
    pub next: Option<LiveObjectCursor>,
}

/// Compacted binary snapshot for a LiveObject at `snapshot_seq`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveObjectSnapshot {
    pub snapshot_seq: u64,
    pub snapshot_bytes: Vec<u8>,
}

/// Single appended CRDT update row from the LiveObject WAL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveObjectUpdateRecord {
    pub seq: u64,
    pub author_id: UserId,
    pub update_bytes: Vec<u8>,
    pub created_at: DateTime<Utc>,
}

/// Full persisted LiveObject state consisting of metadata, optional compacted snapshot, and tail updates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveObjectState {
    pub record: LiveObjectRecord,
    pub snapshot: Option<LiveObjectSnapshot>,
    pub updates: Vec<LiveObjectUpdateRecord>,
}

/// Errors returned by [`LiveObjectRepository`] operations.
#[derive(Debug, thiserror::Error)]
pub enum LiveObjectRepositoryError {
    #[error("live object not found")]
    NotFound,
    #[error("live object name already exists")]
    NameConflict,
    #[error("live object transaction conflicted")]
    TransactionConflict,
    #[error("invalid live object repository request: {0}")]
    InvalidRequest(#[source] anyhow::Error),
    #[error("live object storage engine error: {0}")]
    EngineError(#[source] anyhow::Error),
}

impl From<LiveObjectRepositoryError> for crate::plugin::PluginRepositoryError {
    fn from(error: LiveObjectRepositoryError) -> Self {
        match error {
            LiveObjectRepositoryError::NotFound => Self::NotFound,
            LiveObjectRepositoryError::NameConflict => {
                Self::InvalidRequest(anyhow::anyhow!("live object name already exists"))
            }
            LiveObjectRepositoryError::TransactionConflict => Self::TransactionConflict,
            LiveObjectRepositoryError::InvalidRequest(error) => Self::InvalidRequest(error),
            LiveObjectRepositoryError::EngineError(error) => Self::EngineError(error),
        }
    }
}

/// Outbound storage port for LiveObject metadata, access grants, WAL updates, and snapshots.
#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait LiveObjectRepository: Send + Sync {
    async fn create(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
        new: NewLiveObject,
    ) -> Result<LiveObjectRecord, LiveObjectRepositoryError>;

    async fn get_or_create(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
        new: NewNamedLiveObject,
    ) -> Result<(LiveObjectRecord, bool), LiveObjectRepositoryError>;

    async fn get(
        &self,
        tenant_id: TenantId,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectRecord>, LiveObjectRepositoryError>;

    async fn get_by_name(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        name: &LiveObjectName,
    ) -> Result<Option<LiveObjectRecord>, LiveObjectRepositoryError>;

    async fn list(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        query: LiveObjectQuery,
    ) -> Result<LiveObjectPage, LiveObjectRepositoryError>;

    async fn delete(
        &self,
        tenant_id: TenantId,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectRecord>, LiveObjectRepositoryError>;

    async fn load_state(
        &self,
        tenant_id: TenantId,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectState>, LiveObjectRepositoryError>;

    async fn load_updates_after(
        &self,
        tenant_id: TenantId,
        id: LiveObjectId,
        after_seq: u64,
    ) -> Result<Vec<LiveObjectUpdateRecord>, LiveObjectRepositoryError>;

    async fn append_update(
        &self,
        tenant_id: TenantId,
        id: LiveObjectId,
        author_id: UserId,
        update_bytes: Vec<u8>,
    ) -> Result<LiveObjectUpdateRecord, LiveObjectRepositoryError>;

    async fn compact(
        &self,
        tenant_id: TenantId,
        id: LiveObjectId,
        target_seq: u64,
        snapshot_bytes: Vec<u8>,
    ) -> Result<Option<u64>, LiveObjectRepositoryError>;
}
