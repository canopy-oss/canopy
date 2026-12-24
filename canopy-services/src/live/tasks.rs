//! Background tasks for LiveObject compaction and post-commit effect delivery.

use std::sync::Arc;

use async_trait::async_trait;
use canopy_protocol::{LiveObjectId, UserId};
use canopy_server_event_bus::LiveObjectControlEvent;
use serde::{Deserialize, Serialize};

use crate::tasks::{Task, TaskContext, TaskError, TaskHandler};

use super::{LiveObjectService, LiveObjectServiceError};

const DEFAULT_SHALLOW_SNAPSHOT_THRESHOLD_BYTES: usize = 2 * 1024 * 1024;

mod base64_bytes {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde::{Deserialize, Deserializer, Serializer, de};

    pub(super) fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<u8>, D::Error> {
        let encoded = String::deserialize(deserializer)?;

        STANDARD.decode(encoded).map_err(de::Error::custom)
    }
}

fn map_live_error(error: LiveObjectServiceError) -> TaskError {
    match error {
        LiveObjectServiceError::NotFound
        | LiveObjectServiceError::Forbidden
        | LiveObjectServiceError::InvalidPayload(_) => TaskError::Permanent(error.into()),
        LiveObjectServiceError::Internal(_) => TaskError::Retryable(error.into()),
    }
}

/// Task payload broadcasting a committed LiveObject update or control invalidation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "effect", rename_all = "snake_case")]
pub enum LiveObjectEffectTask {
    Update {
        live_object_id: LiveObjectId,
        seq: u64,
        author_id: UserId,
        #[serde(with = "base64_bytes")]
        update_bytes: Vec<u8>,
    },
    Control {
        live_object_id: LiveObjectId,
        event: LiveObjectControlEvent,
    },
}

impl Task for LiveObjectEffectTask {
    const KIND: &'static str = "live_object.effect";

    fn ordering_key(&self) -> Option<String> {
        let live_object_id = match self {
            Self::Update { live_object_id, .. } | Self::Control { live_object_id, .. } => {
                live_object_id
            }
        };

        Some(format!("live_object:effect:{live_object_id}"))
    }
}

/// Executes a durable [`LiveObjectEffectTask`] via [`LiveObjectService`].
pub struct LiveObjectEffectHandler {
    live: Arc<LiveObjectService>,
}

impl LiveObjectEffectHandler {
    pub fn new(live: Arc<LiveObjectService>) -> Self {
        Self { live }
    }
}

#[async_trait]
impl TaskHandler<LiveObjectEffectTask> for LiveObjectEffectHandler {
    async fn handle(&self, ctx: TaskContext, task: LiveObjectEffectTask) -> Result<(), TaskError> {
        self.live
            .publish_effect(ctx.tenant_id, task)
            .await
            .map_err(map_live_error)
    }
}

/// Task payload requesting snapshot compaction for one LiveObject.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactLiveObjectTask {
    pub live_object_id: LiveObjectId,
}

impl Task for CompactLiveObjectTask {
    const KIND: &'static str = "live_object.compact";

    fn ordering_key(&self) -> Option<String> {
        Some(format!("live_object:compact:{}", self.live_object_id))
    }
}

/// Executes a durable [`CompactLiveObjectTask`] via [`LiveObjectService`].
pub struct CompactLiveObjectHandler {
    live: Arc<LiveObjectService>,
    shallow_threshold_bytes: usize,
}

impl CompactLiveObjectHandler {
    pub fn new(live: Arc<LiveObjectService>) -> Self {
        Self {
            live,
            shallow_threshold_bytes: DEFAULT_SHALLOW_SNAPSHOT_THRESHOLD_BYTES,
        }
    }

    pub fn with_shallow_threshold_bytes(mut self, bytes: usize) -> Self {
        self.shallow_threshold_bytes = bytes;

        self
    }
}

#[async_trait]
impl TaskHandler<CompactLiveObjectTask> for CompactLiveObjectHandler {
    async fn handle(&self, ctx: TaskContext, task: CompactLiveObjectTask) -> Result<(), TaskError> {
        self.live
            .compact_object(
                ctx.tenant_id,
                task.live_object_id,
                self.shallow_threshold_bytes,
            )
            .await
            .map_err(map_live_error)
    }
}
