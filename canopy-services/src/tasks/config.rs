use std::{num::NonZeroU64, time::Duration};

use serde::Deserialize;

use crate::{
    authn::tasks::{SweepOAuthStorageConfig, SweepPendingOAuthConfig, SweepSessionsConfig},
    idempotency::tasks::SweepIdempotencyKeysConfig,
    tasks::SweepTerminalTasksConfig,
};

/// TOML configuration for all periodic sweeper tasks.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkerSweeps {
    pub idempotency_keys: IdempotencyKeysSweep,
    pub terminal_tasks: TerminalTasksSweep,
    pub sessions: IntervalSweep,
    pub oauth_storage: IntervalSweep,
    pub pending_oauth: IntervalSweep,
}

/// TOML configuration for the idempotency-key sweeper task.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IdempotencyKeysSweep {
    pub interval_seconds: NonZeroU64,
    pub batch_size: NonZeroU64,
}

impl Default for IdempotencyKeysSweep {
    fn default() -> Self {
        let defaults = SweepIdempotencyKeysConfig::default();

        Self {
            interval_seconds: NonZeroU64::new(defaults.interval.as_secs()).unwrap(),
            batch_size: NonZeroU64::new(defaults.batch_size).unwrap(),
        }
    }
}

impl From<&IdempotencyKeysSweep> for SweepIdempotencyKeysConfig {
    fn from(value: &IdempotencyKeysSweep) -> Self {
        Self {
            interval: Duration::from_secs(value.interval_seconds.get()),
            batch_size: value.batch_size.get(),
        }
    }
}

/// TOML configuration for the terminal-task sweeper.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TerminalTasksSweep {
    pub interval_seconds: NonZeroU64,
    pub batch_size: NonZeroU64,
    pub retention_seconds: NonZeroU64,
}

impl Default for TerminalTasksSweep {
    fn default() -> Self {
        let defaults = SweepTerminalTasksConfig::default();

        Self {
            interval_seconds: NonZeroU64::new(defaults.interval.as_secs()).unwrap(),
            batch_size: NonZeroU64::new(defaults.batch_size).unwrap(),
            retention_seconds: NonZeroU64::new(defaults.retention.as_secs()).unwrap(),
        }
    }
}

impl From<&TerminalTasksSweep> for SweepTerminalTasksConfig {
    fn from(value: &TerminalTasksSweep) -> Self {
        Self {
            interval: Duration::from_secs(value.interval_seconds.get()),
            batch_size: value.batch_size.get(),
            retention: Duration::from_secs(value.retention_seconds.get()),
        }
    }
}

/// TOML configuration for an interval-only sweeper task.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IntervalSweep {
    pub interval_seconds: NonZeroU64,
}

impl Default for IntervalSweep {
    fn default() -> Self {
        let defaults = SweepSessionsConfig::default();

        Self {
            interval_seconds: NonZeroU64::new(defaults.interval.as_secs()).unwrap(),
        }
    }
}

impl From<&IntervalSweep> for SweepSessionsConfig {
    fn from(value: &IntervalSweep) -> Self {
        Self {
            interval: Duration::from_secs(value.interval_seconds.get()),
        }
    }
}

impl From<&IntervalSweep> for SweepOAuthStorageConfig {
    fn from(value: &IntervalSweep) -> Self {
        Self {
            interval: Duration::from_secs(value.interval_seconds.get()),
        }
    }
}

impl From<&IntervalSweep> for SweepPendingOAuthConfig {
    fn from(value: &IntervalSweep) -> Self {
        Self {
            interval: Duration::from_secs(value.interval_seconds.get()),
        }
    }
}
