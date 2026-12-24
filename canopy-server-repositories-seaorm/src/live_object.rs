//! SeaORM adapter implementing [`LiveObjectRepository`].

use std::num::NonZeroU16;

use async_trait::async_trait;
use canopy_server_repositories::live_object::{
    LiveObjectId, LiveObjectName, LiveObjectPage, LiveObjectQuery, LiveObjectRecord,
    LiveObjectRepository, LiveObjectRepositoryError, LiveObjectState, LiveObjectUpdateRecord,
    NewLiveObject, NewNamedLiveObject, PluginInstanceId, TenantId, UserId,
};
use sea_orm::DatabaseConnection;

use crate::{connection::begin_transaction, error::live_object_error};

pub(crate) mod queries;

const DEFAULT_MAX_PAGE_SIZE: NonZeroU16 = NonZeroU16::new(100).unwrap();

/// SeaORM-backed [`LiveObjectRepository`] supporting PostgreSQL and SQLite.
pub struct SeaOrmLiveObjectRepository {
    db: DatabaseConnection,
    max_page_size: NonZeroU16,
}

impl SeaOrmLiveObjectRepository {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            max_page_size: DEFAULT_MAX_PAGE_SIZE,
        }
    }

    pub fn with_max_page_size(mut self, max_page_size: NonZeroU16) -> Self {
        self.max_page_size = max_page_size;

        self
    }
}

#[async_trait]
impl LiveObjectRepository for SeaOrmLiveObjectRepository {
    async fn create(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
        new: NewLiveObject,
    ) -> Result<LiveObjectRecord, LiveObjectRepositoryError> {
        let tx = begin_transaction(&self.db)
            .await
            .map_err(live_object_error)?;

        let created = queries::create(&tx, tenant_id, actor_id, new).await?;

        tx.commit().await.map_err(live_object_error)?;

        Ok(created)
    }

    async fn get_or_create(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
        new: NewNamedLiveObject,
    ) -> Result<(LiveObjectRecord, bool), LiveObjectRepositoryError> {
        let tx = begin_transaction(&self.db)
            .await
            .map_err(live_object_error)?;

        let result = queries::get_or_create(&tx, tenant_id, actor_id, new).await?;

        tx.commit().await.map_err(live_object_error)?;

        Ok(result)
    }

    async fn get(
        &self,
        tenant_id: TenantId,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectRecord>, LiveObjectRepositoryError> {
        queries::get(&self.db, tenant_id, id).await
    }

    async fn get_by_name(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        name: &LiveObjectName,
    ) -> Result<Option<LiveObjectRecord>, LiveObjectRepositoryError> {
        queries::get_by_name(&self.db, tenant_id, instance_id, name).await
    }

    async fn list(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        query: LiveObjectQuery,
    ) -> Result<LiveObjectPage, LiveObjectRepositoryError> {
        queries::list(&self.db, tenant_id, instance_id, query, self.max_page_size).await
    }

    async fn delete(
        &self,
        tenant_id: TenantId,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectRecord>, LiveObjectRepositoryError> {
        let tx = begin_transaction(&self.db)
            .await
            .map_err(live_object_error)?;

        let deleted = queries::delete(&tx, tenant_id, id).await?;

        tx.commit().await.map_err(live_object_error)?;

        Ok(deleted)
    }

    async fn load_state(
        &self,
        tenant_id: TenantId,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectState>, LiveObjectRepositoryError> {
        let tx = begin_transaction(&self.db)
            .await
            .map_err(live_object_error)?;

        let state = queries::load_state(&tx, tenant_id, id).await?;

        tx.commit().await.map_err(live_object_error)?;

        Ok(state)
    }

    async fn load_updates_after(
        &self,
        tenant_id: TenantId,
        id: LiveObjectId,
        after_seq: u64,
    ) -> Result<Vec<LiveObjectUpdateRecord>, LiveObjectRepositoryError> {
        queries::load_updates_after(&self.db, tenant_id, id, after_seq).await
    }

    async fn append_update(
        &self,
        tenant_id: TenantId,
        id: LiveObjectId,
        author_id: UserId,
        update_bytes: Vec<u8>,
    ) -> Result<LiveObjectUpdateRecord, LiveObjectRepositoryError> {
        let tx = begin_transaction(&self.db)
            .await
            .map_err(live_object_error)?;

        let appended = queries::append_update(&tx, tenant_id, id, author_id, update_bytes).await?;

        tx.commit().await.map_err(live_object_error)?;

        Ok(appended)
    }

    async fn compact(
        &self,
        tenant_id: TenantId,
        id: LiveObjectId,
        target_seq: u64,
        snapshot_bytes: Vec<u8>,
    ) -> Result<Option<u64>, LiveObjectRepositoryError> {
        let tx = begin_transaction(&self.db)
            .await
            .map_err(live_object_error)?;

        let byte_size = queries::compact(&tx, tenant_id, id, target_seq, snapshot_bytes).await?;

        tx.commit().await.map_err(live_object_error)?;

        Ok(byte_size)
    }
}
