use std::num::NonZeroU16;

use async_trait::async_trait;
use canopy_server_repositories::{
    acp_session::{
        AcpSession, AcpSessionRepositoryError, NewAcpSession, NewAcpSessionSubscription,
    },
    idempotency::{IdempotencyResponse, IdempotencyScope},
    live_object::{
        LiveObjectId, LiveObjectName, LiveObjectPage, LiveObjectQuery, LiveObjectRecord,
        LiveObjectState, LiveObjectUpdateRecord, NewLiveObject, NewNamedLiveObject,
    },
    plugin::*,
    tenant::TenantId,
    users::{User, UserId, UserPage, UserQuery, UserRepositoryError},
};
use chrono::{DateTime, Utc};
use sea_orm::{DatabaseConnection, DatabaseTransaction};

use crate::{connection::begin_transaction, error::plugin_error};

pub(crate) mod queries;

const DEFAULT_MAX_PAGE_SIZE: NonZeroU16 = NonZeroU16::new(100).unwrap();

fn map_user_error(error: UserRepositoryError) -> PluginRepositoryError {
    match error {
        UserRepositoryError::NotFound => PluginRepositoryError::NotFound,
        UserRepositoryError::TransactionConflict => PluginRepositoryError::TransactionConflict,
        UserRepositoryError::InvalidRequest(error) => PluginRepositoryError::InvalidRequest(error),
        UserRepositoryError::EngineError(error) => PluginRepositoryError::EngineError(error),
        other => PluginRepositoryError::EngineError(other.into()),
    }
}

pub struct SeaOrmPluginRepository {
    db: DatabaseConnection,
    max_page_size: NonZeroU16,
}

impl SeaOrmPluginRepository {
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
impl PluginRepository for SeaOrmPluginRepository {
    async fn access_path(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
        id: PluginInstanceId,
    ) -> Result<Vec<InstanceAccess>, PluginRepositoryError> {
        queries::access(&self.db, tenant_id, actor_id, id, AccessScope::Ancestors).await
    }

    async fn create_instance(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
        instance: NewPluginInstance,
    ) -> Result<PluginInstance, PluginRepositoryError> {
        queries::create_instance(&self.db, tenant_id, actor_id, instance).await
    }

    async fn get_instance(
        &self,
        tenant_id: TenantId,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRepositoryError> {
        queries::get_instance(&self.db, tenant_id, id).await
    }

    async fn delete_instance(
        &self,
        tenant_id: TenantId,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRepositoryError> {
        queries::delete_instance(&self.db, tenant_id, id).await
    }

    async fn update_config(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
        id: PluginInstanceId,
        patch: JsonObject,
    ) -> Result<PluginInstance, PluginRepositoryError> {
        let mut transaction = self.begin_transaction(tenant_id, actor_id).await?;

        let updated = transaction.update_config(id, patch).await?;

        transaction.commit().await?;

        Ok(updated)
    }

    async fn update_metadata(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
        id: PluginInstanceId,
        patch: JsonObject,
    ) -> Result<PluginInstance, PluginRepositoryError> {
        let mut transaction = self.begin_transaction(tenant_id, actor_id).await?;

        let updated = transaction.update_metadata(id, patch).await?;

        transaction.commit().await?;

        Ok(updated)
    }

    async fn put_object(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        actor_id: UserId,
        object: Put,
    ) -> Result<Object, PluginRepositoryError> {
        queries::put_object(&self.db, tenant_id, instance_id, actor_id, object).await
    }

    async fn get_object(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        key: CompositeKey,
    ) -> Result<Option<Object>, PluginRepositoryError> {
        queries::get_object(&self.db, tenant_id, instance_id, key).await
    }

    async fn query_objects(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        query: Query,
    ) -> Result<ObjectPage, PluginRepositoryError> {
        queries::query_objects(&self.db, tenant_id, instance_id, query, self.max_page_size).await
    }

    async fn delete_object(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        key: CompositeKey,
    ) -> Result<Option<Object>, PluginRepositoryError> {
        queries::delete_object(&self.db, tenant_id, instance_id, key).await
    }

    async fn effective_policy(
        &self,
        tenant_id: TenantId,
        id: PluginInstanceId,
    ) -> Result<PluginPolicy, PluginRepositoryError> {
        queries::effective_policy(&self.db, tenant_id, id).await
    }

    async fn upsert_installed_plugin(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
        plugin: NewInstalledPlugin,
    ) -> Result<InstalledPlugin, PluginRepositoryError> {
        queries::upsert_installed_plugin(&self.db, tenant_id, actor_id, plugin).await
    }

    async fn get_installed_plugin(
        &self,
        tenant_id: TenantId,
        name: &PluginName,
    ) -> Result<Option<InstalledPlugin>, PluginRepositoryError> {
        queries::get_installed_plugin(&self.db, tenant_id, name).await
    }

    async fn list_installed_plugins(
        &self,
        tenant_id: TenantId,
    ) -> Result<Vec<InstalledPlugin>, PluginRepositoryError> {
        queries::list_installed_plugins(&self.db, tenant_id).await
    }

    async fn delete_installed_plugin(
        &self,
        tenant_id: TenantId,
        name: &PluginName,
    ) -> Result<Option<InstalledPlugin>, PluginRepositoryError> {
        queries::delete_installed_plugin(&self.db, tenant_id, name).await
    }

    async fn count_instances_for_plugin(
        &self,
        tenant_id: TenantId,
        name: &PluginName,
    ) -> Result<u64, PluginRepositoryError> {
        queries::count_instances_for_plugin(&self.db, tenant_id, name).await
    }

    async fn count_installed_plugin_digest(
        &self,
        digest: &PluginDigest,
    ) -> Result<u64, PluginRepositoryError> {
        queries::count_installed_plugin_digest(&self.db, digest).await
    }

    async fn upsert_default_plugin(
        &self,
        plugin: NewInstalledPlugin,
    ) -> Result<InstalledPlugin, PluginRepositoryError> {
        queries::upsert_default_plugin(&self.db, plugin).await
    }

    async fn get_default_plugin(
        &self,
        name: &PluginName,
    ) -> Result<Option<InstalledPlugin>, PluginRepositoryError> {
        queries::get_default_plugin(&self.db, name).await
    }

    async fn list_default_plugins(&self) -> Result<Vec<InstalledPlugin>, PluginRepositoryError> {
        queries::list_default_plugins(&self.db).await
    }

    async fn delete_default_plugin(
        &self,
        name: &PluginName,
    ) -> Result<Option<InstalledPlugin>, PluginRepositoryError> {
        queries::delete_default_plugin(&self.db, name).await
    }

    async fn count_unoverridden_instances_for_default_plugin(
        &self,
        name: &PluginName,
    ) -> Result<u64, PluginRepositoryError> {
        queries::count_unoverridden_instances_for_default_plugin(&self.db, name).await
    }

    async fn touch_plugin_blob(
        &self,
        digest: &PluginDigest,
        now: DateTime<Utc>,
    ) -> Result<(), PluginRepositoryError> {
        queries::touch_plugin_blob(&self.db, digest, now).await
    }

    async fn list_expired_unreferenced_plugin_blobs(
        &self,
        cutoff: DateTime<Utc>,
        limit: u64,
    ) -> Result<Vec<PluginDigest>, PluginRepositoryError> {
        queries::list_expired_unreferenced_plugin_blobs(&self.db, cutoff, limit).await
    }

    async fn begin_blob_sweep_transaction(
        &self,
    ) -> Result<Box<dyn PluginBlobSweepTransaction>, PluginRepositoryError> {
        let tx = begin_transaction(&self.db).await.map_err(plugin_error)?;

        Ok(Box::new(SeaOrmPluginBlobSweepTransaction { tx }))
    }

    async fn begin_transaction(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
    ) -> Result<Box<dyn PluginRepositoryTransaction>, PluginRepositoryError> {
        let tx = begin_transaction(&self.db).await.map_err(plugin_error)?;

        Ok(Box::new(SeaOrmPluginTransaction {
            tenant_id,
            actor_id,
            max_page_size: self.max_page_size,
            tx,
        }))
    }
}

struct SeaOrmPluginTransaction {
    tenant_id: TenantId,
    actor_id: UserId,
    max_page_size: NonZeroU16,
    tx: DatabaseTransaction,
}

#[async_trait]
impl PluginRepositoryTransaction for SeaOrmPluginTransaction {
    async fn access(
        &mut self,
        id: PluginInstanceId,
        scope: AccessScope,
    ) -> Result<Vec<InstanceAccess>, PluginRepositoryError> {
        queries::access(&self.tx, self.tenant_id, self.actor_id, id, scope).await
    }

    async fn access_for_user(
        &mut self,
        user_id: UserId,
        id: PluginInstanceId,
        scope: AccessScope,
    ) -> Result<Vec<InstanceAccess>, PluginRepositoryError> {
        queries::access(&self.tx, self.tenant_id, user_id, id, scope).await
    }

    async fn get_user(&mut self, user_id: UserId) -> Result<Option<User>, PluginRepositoryError> {
        crate::user::queries::get(&self.tx, self.tenant_id, user_id)
            .await
            .map_err(map_user_error)
    }

    async fn query_users(&mut self, query: UserQuery) -> Result<UserPage, PluginRepositoryError> {
        crate::user::queries::query(&self.tx, self.tenant_id, query, self.max_page_size)
            .await
            .map_err(map_user_error)
    }

    async fn effective_policy(
        &mut self,
        id: PluginInstanceId,
    ) -> Result<PluginPolicy, PluginRepositoryError> {
        queries::effective_policy(&self.tx, self.tenant_id, id).await
    }

    async fn list_children(
        &mut self,
        parent: PluginInstanceId,
        query: ChildQuery,
    ) -> Result<ChildPage, PluginRepositoryError> {
        queries::list_children(
            &self.tx,
            self.tenant_id,
            self.actor_id,
            parent,
            query,
            self.max_page_size,
        )
        .await
    }

    async fn update_access_policy(
        &mut self,
        id: PluginInstanceId,
        policy: PluginPolicy,
    ) -> Result<PluginInstance, PluginRepositoryError> {
        queries::update_access_policy(&self.tx, self.tenant_id, self.actor_id, id, policy).await
    }

    async fn create_instance(
        &mut self,
        instance: NewPluginInstance,
    ) -> Result<PluginInstance, PluginRepositoryError> {
        queries::create_instance(&self.tx, self.tenant_id, self.actor_id, instance).await
    }

    async fn get_instance(
        &mut self,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRepositoryError> {
        queries::get_instance(&self.tx, self.tenant_id, id).await
    }

    async fn delete_instance(
        &mut self,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRepositoryError> {
        queries::delete_instance(&self.tx, self.tenant_id, id).await
    }

    async fn update_config(
        &mut self,
        id: PluginInstanceId,
        patch: JsonObject,
    ) -> Result<PluginInstance, PluginRepositoryError> {
        queries::patch_instance(
            &self.tx,
            self.tenant_id,
            self.actor_id,
            id,
            queries::Document::Config,
            patch,
        )
        .await
    }

    async fn update_metadata(
        &mut self,
        id: PluginInstanceId,
        patch: JsonObject,
    ) -> Result<PluginInstance, PluginRepositoryError> {
        queries::patch_instance(
            &self.tx,
            self.tenant_id,
            self.actor_id,
            id,
            queries::Document::Metadata,
            patch,
        )
        .await
    }

    async fn put_object(
        &mut self,
        instance_id: PluginInstanceId,
        object: Put,
    ) -> Result<Object, PluginRepositoryError> {
        queries::put_object(&self.tx, self.tenant_id, instance_id, self.actor_id, object).await
    }

    async fn get_object(
        &mut self,
        instance_id: PluginInstanceId,
        key: CompositeKey,
    ) -> Result<Option<Object>, PluginRepositoryError> {
        queries::get_object(&self.tx, self.tenant_id, instance_id, key).await
    }

    async fn query_objects(
        &mut self,
        instance_id: PluginInstanceId,
        query: Query,
    ) -> Result<ObjectPage, PluginRepositoryError> {
        queries::query_objects(
            &self.tx,
            self.tenant_id,
            instance_id,
            query,
            self.max_page_size,
        )
        .await
    }

    async fn delete_object(
        &mut self,
        instance_id: PluginInstanceId,
        key: CompositeKey,
    ) -> Result<Option<Object>, PluginRepositoryError> {
        queries::delete_object(&self.tx, self.tenant_id, instance_id, key).await
    }

    async fn create_live_object(
        &mut self,
        new: NewLiveObject,
    ) -> Result<LiveObjectRecord, PluginRepositoryError> {
        crate::live_object::queries::create(&self.tx, self.tenant_id, self.actor_id, new)
            .await
            .map_err(Into::into)
    }

    async fn get_or_create_live_object(
        &mut self,
        new: NewNamedLiveObject,
    ) -> Result<(LiveObjectRecord, bool), PluginRepositoryError> {
        crate::live_object::queries::get_or_create(&self.tx, self.tenant_id, self.actor_id, new)
            .await
            .map_err(Into::into)
    }

    async fn get_live_object(
        &mut self,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectRecord>, PluginRepositoryError> {
        crate::live_object::queries::get(&self.tx, self.tenant_id, id)
            .await
            .map_err(Into::into)
    }

    async fn get_live_object_by_name(
        &mut self,
        instance_id: PluginInstanceId,
        name: &LiveObjectName,
    ) -> Result<Option<LiveObjectRecord>, PluginRepositoryError> {
        crate::live_object::queries::get_by_name(&self.tx, self.tenant_id, instance_id, name)
            .await
            .map_err(Into::into)
    }

    async fn list_live_objects(
        &mut self,
        instance_id: PluginInstanceId,
        query: LiveObjectQuery,
    ) -> Result<LiveObjectPage, PluginRepositoryError> {
        crate::live_object::queries::list(
            &self.tx,
            self.tenant_id,
            instance_id,
            query,
            self.max_page_size,
        )
        .await
        .map_err(Into::into)
    }

    async fn delete_live_object(
        &mut self,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectRecord>, PluginRepositoryError> {
        crate::live_object::queries::delete(&self.tx, self.tenant_id, id)
            .await
            .map_err(Into::into)
    }

    async fn load_live_object_state(
        &mut self,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectState>, PluginRepositoryError> {
        crate::live_object::queries::load_state(&self.tx, self.tenant_id, id)
            .await
            .map_err(Into::into)
    }

    async fn append_live_object_update(
        &mut self,
        id: LiveObjectId,
        update_bytes: Vec<u8>,
    ) -> Result<LiveObjectUpdateRecord, PluginRepositoryError> {
        crate::live_object::queries::append_update(
            &self.tx,
            self.tenant_id,
            id,
            self.actor_id,
            update_bytes,
        )
        .await
        .map_err(Into::into)
    }

    async fn create_acp_session(
        &mut self,
        session: NewAcpSession,
        subscriptions: Vec<NewAcpSessionSubscription>,
    ) -> Result<AcpSession, PluginRepositoryError> {
        crate::acp_session::queries::create(&self.tx, self.tenant_id, session, subscriptions)
            .await
            .map_err(|error| match error {
                AcpSessionRepositoryError::NotFound => PluginRepositoryError::NotFound,
                AcpSessionRepositoryError::TransactionConflict => {
                    PluginRepositoryError::TransactionConflict
                }
                AcpSessionRepositoryError::Storage(error) => {
                    PluginRepositoryError::EngineError(error)
                }
            })
    }

    async fn complete_idempotency_key(
        &mut self,
        scope: &IdempotencyScope,
        lease_token: uuid::Uuid,
        response: IdempotencyResponse,
    ) -> Result<bool, PluginRepositoryError> {
        crate::idempotency::queries::complete(&self.tx, scope, lease_token, response)
            .await
            .map_err(crate::idempotency::queries::map_to_plugin_error)
    }

    async fn enqueue_tasks(
        &mut self,
        tasks: Vec<canopy_server_repositories::task::NewTask>,
    ) -> Result<Vec<canopy_server_repositories::task::TaskId>, PluginRepositoryError> {
        crate::task::queries::enqueue(&self.tx, tasks)
            .await
            .map_err(crate::task::queries::map_to_plugin_error)
    }

    async fn upsert_installed_plugin(
        &mut self,
        plugin: NewInstalledPlugin,
    ) -> Result<InstalledPlugin, PluginRepositoryError> {
        queries::upsert_installed_plugin(&self.tx, self.tenant_id, self.actor_id, plugin).await
    }

    async fn get_installed_plugin(
        &mut self,
        name: &PluginName,
    ) -> Result<Option<InstalledPlugin>, PluginRepositoryError> {
        queries::get_installed_plugin(&self.tx, self.tenant_id, name).await
    }

    async fn list_installed_plugins(
        &mut self,
    ) -> Result<Vec<InstalledPlugin>, PluginRepositoryError> {
        queries::list_installed_plugins(&self.tx, self.tenant_id).await
    }

    async fn delete_installed_plugin(
        &mut self,
        name: &PluginName,
    ) -> Result<Option<InstalledPlugin>, PluginRepositoryError> {
        queries::delete_installed_plugin(&self.tx, self.tenant_id, name).await
    }

    async fn get_default_plugin(
        &mut self,
        name: &PluginName,
    ) -> Result<Option<InstalledPlugin>, PluginRepositoryError> {
        queries::get_default_plugin(&self.tx, name).await
    }

    async fn disable_default_plugin(
        &mut self,
        name: &PluginName,
    ) -> Result<(), PluginRepositoryError> {
        queries::disable_default_plugin(&self.tx, self.tenant_id, self.actor_id, name).await
    }

    async fn enable_default_plugin(
        &mut self,
        name: &PluginName,
    ) -> Result<(), PluginRepositoryError> {
        queries::enable_default_plugin(&self.tx, self.tenant_id, name).await
    }

    async fn count_instances_for_plugin(
        &mut self,
        name: &PluginName,
    ) -> Result<u64, PluginRepositoryError> {
        queries::count_instances_for_plugin(&self.tx, self.tenant_id, name).await
    }

    async fn touch_plugin_blob(
        &mut self,
        digest: &PluginDigest,
        now: DateTime<Utc>,
    ) -> Result<(), PluginRepositoryError> {
        queries::touch_plugin_blob(&self.tx, digest, now).await
    }

    async fn get_root_plugin_instance(
        &mut self,
    ) -> Result<PluginInstanceId, PluginRepositoryError> {
        queries::get_root_plugin_instance(&self.tx, self.tenant_id).await
    }

    async fn set_root_plugin_instance(
        &mut self,
        root_plugin_instance: PluginInstanceId,
    ) -> Result<(), PluginRepositoryError> {
        queries::set_root_plugin_instance(&self.tx, self.tenant_id, root_plugin_instance).await
    }

    async fn commit(self: Box<Self>) -> Result<(), PluginRepositoryError> {
        self.tx.commit().await.map_err(plugin_error)?;

        Ok(())
    }

    async fn rollback(self: Box<Self>) -> Result<(), PluginRepositoryError> {
        self.tx.rollback().await.map_err(plugin_error)?;

        Ok(())
    }
}

struct SeaOrmPluginBlobSweepTransaction {
    tx: DatabaseTransaction,
}

#[async_trait]
impl PluginBlobSweepTransaction for SeaOrmPluginBlobSweepTransaction {
    async fn lock_expired_unreferenced(
        &mut self,
        digest: &PluginDigest,
        cutoff: DateTime<Utc>,
    ) -> Result<bool, PluginRepositoryError> {
        queries::lock_expired_unreferenced_plugin_blob(&self.tx, digest, cutoff).await
    }

    async fn delete_blob_record(
        &mut self,
        digest: &PluginDigest,
    ) -> Result<(), PluginRepositoryError> {
        queries::delete_plugin_blob_record(&self.tx, digest).await
    }

    async fn commit(self: Box<Self>) -> Result<(), PluginRepositoryError> {
        self.tx.commit().await.map_err(plugin_error)?;

        Ok(())
    }

    async fn rollback(self: Box<Self>) -> Result<(), PluginRepositoryError> {
        self.tx.rollback().await.map_err(plugin_error)?;

        Ok(())
    }
}
