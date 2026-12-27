use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use canopy_server_repositories::task::TaskRepository;
use chrono::{Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};

use super::ScheduledTask;

const DEFAULT_SWEEP_INTERVAL: Duration = Duration::from_secs(60);
const DEFAULT_SWEEP_BATCH_SIZE: u64 = 1000;
const DEFAULT_COMPLETED_TASK_RETENTION: Duration = Duration::from_secs(24 * 60 * 60);

/// Schedule, batch, and retention settings for [`SweepTerminalTasks`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SweepTerminalTasksConfig {
    #[serde(with = "humantime_serde")]
    pub interval: Duration,
    pub batch_size: u64,
    #[serde(with = "humantime_serde")]
    pub retention: Duration,
}

impl Default for SweepTerminalTasksConfig {
    fn default() -> Self {
        Self {
            interval: DEFAULT_SWEEP_INTERVAL,
            batch_size: DEFAULT_SWEEP_BATCH_SIZE,
            retention: DEFAULT_COMPLETED_TASK_RETENTION,
        }
    }
}

/// Periodically deletes completed and failed background tasks past retention in bounded batches.
pub struct SweepTerminalTasks {
    repository: Arc<dyn TaskRepository>,
    config: SweepTerminalTasksConfig,
}

impl SweepTerminalTasks {
    pub fn new(repository: Arc<dyn TaskRepository>, config: SweepTerminalTasksConfig) -> Self {
        Self { repository, config }
    }
}

#[async_trait]
impl ScheduledTask for SweepTerminalTasks {
    fn name(&self) -> &'static str {
        "sweep_terminal_tasks"
    }

    fn interval(&self) -> Duration {
        self.config.interval
    }

    async fn run(&self) -> anyhow::Result<()> {
        let retention = ChronoDuration::from_std(self.config.retention)
            .unwrap_or_else(|_| ChronoDuration::hours(24));

        let deleted = self
            .repository
            .delete_terminal_before(Utc::now() - retention, self.config.batch_size.max(1))
            .await?;

        if deleted > 0 {
            tracing::info!(deleted, "swept terminal background tasks");
        } else {
            tracing::debug!(deleted, "swept terminal background tasks");
        }

        Ok(())
    }
}
