use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use canopy_server_repositories::plugin::PluginRepository;
use chrono::{Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    object_storage::{ObjectKey, ObjectStorage},
    tasks::ScheduledTask,
};

use super::plugin_archive_key;

const DEFAULT_SWEEP_INTERVAL: Duration = Duration::from_secs(5 * 60);
const DEFAULT_GRACE_PERIOD: Duration = Duration::from_secs(15 * 60);
const DEFAULT_SWEEP_BATCH_SIZE: u64 = 100;

/// Schedule, grace period, and batch size settings for [`SweepPluginBlobs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SweepPluginBlobsConfig {
    #[serde(with = "humantime_serde")]
    pub interval: Duration,
    #[serde(with = "humantime_serde")]
    pub grace_period: Duration,
    pub batch_size: u64,
}

impl Default for SweepPluginBlobsConfig {
    fn default() -> Self {
        Self {
            interval: DEFAULT_SWEEP_INTERVAL,
            grace_period: DEFAULT_GRACE_PERIOD,
            batch_size: DEFAULT_SWEEP_BATCH_SIZE,
        }
    }
}

/// Periodically removes unreferenced plugin `.tgz` blobs from [`ObjectStorage`] after a grace period.
pub struct SweepPluginBlobs {
    plugins: Arc<dyn PluginRepository>,
    storage: Arc<dyn ObjectStorage>,
    prefix: ObjectKey,
    config: SweepPluginBlobsConfig,
}

impl SweepPluginBlobs {
    pub fn new(
        plugins: Arc<dyn PluginRepository>,
        storage: Arc<dyn ObjectStorage>,
        prefix: ObjectKey,
        config: SweepPluginBlobsConfig,
    ) -> Self {
        Self {
            plugins,
            storage,
            prefix,
            config,
        }
    }
}

#[async_trait]
impl ScheduledTask for SweepPluginBlobs {
    fn name(&self) -> &'static str {
        "sweep_plugin_blobs"
    }

    fn interval(&self) -> Duration {
        self.config.interval
    }

    async fn run(&self) -> anyhow::Result<()> {
        let grace = ChronoDuration::from_std(self.config.grace_period)
            .unwrap_or_else(|_| ChronoDuration::minutes(15));

        let cutoff = Utc::now() - grace;

        let candidates = self
            .plugins
            .list_expired_unreferenced_plugin_blobs(cutoff, self.config.batch_size.max(1))
            .await?;

        let mut deleted: u64 = 0;

        for digest in candidates {
            let mut tx = self.plugins.begin_blob_sweep_transaction().await?;

            if !tx.lock_expired_unreferenced(&digest, cutoff).await? {
                continue;
            }

            let key = plugin_archive_key(&self.prefix, &digest);

            self.storage.delete(&key).await?;

            tx.delete_blob_record(&digest).await?;
            tx.commit().await?;

            deleted += 1;
        }

        if deleted > 0 {
            tracing::info!(deleted, "swept unreferenced plugin blobs");
        } else {
            tracing::debug!(deleted, "swept unreferenced plugin blobs");
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use canopy_protocol::PluginDigest;
    use canopy_server_repositories::plugin::{
        MockPluginBlobSweepTransaction, MockPluginRepository,
    };

    use crate::object_storage::{MockObjectStorage, ObjectStorageError};

    use super::*;

    #[tokio::test]
    async fn deletes_locked_expired_unreferenced_blobs_and_skips_re_referenced_ones() {
        let expired = PluginDigest::new("a".repeat(64)).unwrap();
        let re_referenced = PluginDigest::new("b".repeat(64)).unwrap();
        let prefix: ObjectKey = "plugins".parse().unwrap();
        let expected_key = plugin_archive_key(&prefix, &expired);

        let expired_for_list = expired.clone();
        let re_referenced_for_list = re_referenced.clone();
        let expired_for_tx = expired.clone();
        let mut plugins = MockPluginRepository::new();

        plugins
            .expect_list_expired_unreferenced_plugin_blobs()
            .once()
            .returning(move |_, _| {
                Ok(vec![
                    expired_for_list.clone(),
                    re_referenced_for_list.clone(),
                ])
            });

        plugins
            .expect_begin_blob_sweep_transaction()
            .times(2)
            .returning(move || {
                let expired_digest = expired_for_tx.clone();
                let mut tx = MockPluginBlobSweepTransaction::new();

                tx.expect_lock_expired_unreferenced()
                    .once()
                    .returning(move |digest, _| Ok(digest == &expired_digest));

                tx.expect_delete_blob_record().returning(|_| Ok(()));
                tx.expect_commit().returning(|| Ok(()));

                Ok(Box::new(tx))
            });

        let mut storage = MockObjectStorage::new();

        storage
            .expect_delete()
            .once()
            .withf(move |key| key == &expected_key)
            .returning(|_| Ok(()));

        let sweeper = SweepPluginBlobs::new(
            Arc::new(plugins),
            Arc::new(storage),
            prefix,
            SweepPluginBlobsConfig::default(),
        );

        sweeper.run().await.unwrap();
    }

    #[tokio::test]
    async fn keeps_blob_record_when_object_storage_delete_fails() {
        let expired = PluginDigest::new("c".repeat(64)).unwrap();
        let expired_for_list = expired.clone();
        let prefix: ObjectKey = "plugins".parse().unwrap();
        let mut plugins = MockPluginRepository::new();

        plugins
            .expect_list_expired_unreferenced_plugin_blobs()
            .once()
            .returning(move |_, _| Ok(vec![expired_for_list.clone()]));

        plugins
            .expect_begin_blob_sweep_transaction()
            .once()
            .returning(|| {
                let mut tx = MockPluginBlobSweepTransaction::new();

                tx.expect_lock_expired_unreferenced()
                    .once()
                    .returning(|_, _| Ok(true));

                tx.expect_delete_blob_record().times(0);
                tx.expect_commit().times(0);

                Ok(Box::new(tx))
            });

        let mut storage = MockObjectStorage::new();

        storage.expect_delete().once().returning(|_| {
            Err(ObjectStorageError::Storage(anyhow::anyhow!(
                "transient S3 error"
            )))
        });

        let sweeper = SweepPluginBlobs::new(
            Arc::new(plugins),
            Arc::new(storage),
            prefix,
            SweepPluginBlobsConfig::default(),
        );

        assert!(sweeper.run().await.is_err());
    }
}
