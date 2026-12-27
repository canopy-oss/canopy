use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use canopy_server_repositories::idempotency::IdempotencyRepository;
use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::tasks::ScheduledTask;

const DEFAULT_SWEEP_INTERVAL: Duration = Duration::from_secs(60);
const DEFAULT_SWEEP_BATCH_SIZE: u64 = 1000;

/// Schedule and batch settings for [`SweepIdempotencyKeys`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SweepIdempotencyKeysConfig {
    #[serde(with = "humantime_serde")]
    pub interval: Duration,
    pub batch_size: u64,
}

impl Default for SweepIdempotencyKeysConfig {
    fn default() -> Self {
        Self {
            interval: DEFAULT_SWEEP_INTERVAL,
            batch_size: DEFAULT_SWEEP_BATCH_SIZE,
        }
    }
}

/// Periodically deletes expired RPC idempotency keys in bounded batches.
pub struct SweepIdempotencyKeys {
    repository: Arc<dyn IdempotencyRepository>,
    config: SweepIdempotencyKeysConfig,
}

impl SweepIdempotencyKeys {
    pub fn new(
        repository: Arc<dyn IdempotencyRepository>,
        config: SweepIdempotencyKeysConfig,
    ) -> Self {
        Self { repository, config }
    }
}

#[async_trait]
impl ScheduledTask for SweepIdempotencyKeys {
    fn name(&self) -> &'static str {
        "sweep_idempotency_keys"
    }

    fn interval(&self) -> Duration {
        self.config.interval
    }

    async fn run(&self) -> anyhow::Result<()> {
        let deleted = self
            .repository
            .delete_expired(Utc::now(), self.config.batch_size.max(1))
            .await?;

        if deleted > 0 {
            tracing::info!(deleted, "swept expired idempotency keys");
        } else {
            tracing::debug!(deleted, "swept expired idempotency keys");
        }

        Ok(())
    }
}
