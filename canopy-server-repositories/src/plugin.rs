use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub mod object;

pub use canopy_protocol::{
    GroupId, JsonObject, PluginDigest, PluginInstanceId, PluginName, PluginPolicy, PluginVersion,
};
pub use object::{
    CollectionKey, CompositeKey, Direction, Object, ObjectCursor, ObjectPage, ObjectQuery as Query,
    ObjectQuery, Put, RangeFilter, RangeKey, StorageKeyError, StoredObject,
};

/// Exclusive position in a directory ordered by creation time and instance ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildCursor {
    pub created_at: DateTime<Utc>,
    pub id: PluginInstanceId,
}

impl From<&PluginInstance> for ChildCursor {
    fn from(instance: &PluginInstance) -> Self {
        Self {
            created_at: instance.created_at,
            id: instance.id,
        }
    }
}

/// A page of direct children, optionally restricted to one plugin package name.
#[derive(Debug, Clone)]
pub struct ChildQuery {
    pub plugin: Option<PluginName>,
    pub after: Option<ChildCursor>,
    pub limit: std::num::NonZeroU16,
}

/// One page of child plugin instances and its next pagination cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildPage {
    pub children: Vec<PluginInstance>,
    pub next: Option<ChildCursor>,
}

/// Installed plugin instance record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginInstance {
    pub id: PluginInstanceId,
    pub plugin: PluginName,
    pub parent: Option<PluginInstanceId>,
    pub config: JsonObject,
    pub metadata: JsonObject,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub created_by: UserId,
    pub updated_by: UserId,
}

/// Public summary of a plugin instance without server-only configuration or metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginDescription {
    pub instance_id: PluginInstanceId,
    pub name: PluginName,
    pub version: PluginVersion,
}

/// Parameters for creating a new plugin instance.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewPluginInstance {
    pub plugin: PluginName,
    pub parent: Option<PluginInstanceId>,
    #[serde(default)]
    pub config: JsonObject,
    #[serde(default)]
    pub metadata: JsonObject,
}

/// Plugin package installed in a tenant's catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledPlugin {
    pub name: PluginName,
    pub version: PluginVersion,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub config_schema: Option<serde_json::Value>,
    pub digest: PluginDigest,
    pub installed_at: DateTime<Utc>,
    pub installed_by: UserId,
}

/// Parameters for installing or replacing a plugin package in a tenant's catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewInstalledPlugin {
    pub name: PluginName,
    pub version: PluginVersion,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub config_schema: Option<serde_json::Value>,
    pub digest: PluginDigest,
}

use crate::{
    acp_session::{AcpSession, NewAcpSession, NewAcpSessionSubscription},
    idempotency::{IdempotencyResponse, IdempotencyScope},
    live_object::{
        LiveObjectName, LiveObjectPage, LiveObjectQuery, LiveObjectRecord, LiveObjectState,
        LiveObjectUpdateRecord, NewLiveObject, NewNamedLiveObject,
    },
    tenant::TenantId,
    users::{User, UserId, UserPage, UserQuery},
};
use canopy_protocol::LiveObjectId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessMode {
    Inherited,
    Public,
    Membership,
}

/// Access facts for one active tenant user.
#[derive(Debug, Clone, Copy)]
pub struct InstanceAccess {
    pub id: PluginInstanceId,
    pub mode: AccessMode,
    pub member: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum AccessScope {
    Ancestors,
    Subtree,
}

#[derive(Debug, thiserror::Error)]
pub enum PluginRepositoryError {
    #[error("plugin transaction conflicted")]
    TransactionConflict,
    #[error("plugin instance not found")]
    NotFound,
    #[error("invalid plugin repository request: {0}")]
    InvalidRequest(#[source] anyhow::Error),
    #[error("plugin storage engine error: {0}")]
    EngineError(#[source] anyhow::Error),
}

#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait PluginRepository: Send + Sync {
    /// Returns unordered access facts from the target through its first explicit policy.
    async fn access_path(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
        id: PluginInstanceId,
    ) -> Result<Vec<InstanceAccess>, PluginRepositoryError>;

    async fn create_instance(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
        instance: NewPluginInstance,
    ) -> Result<PluginInstance, PluginRepositoryError>;

    async fn get_instance(
        &self,
        tenant_id: TenantId,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRepositoryError>;

    /// Deletes the instance and its descendants, returning the deleted instance.
    async fn delete_instance(
        &self,
        tenant_id: TenantId,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRepositoryError>;

    /// Merges `patch` into the config of `id`.
    async fn update_config(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
        id: PluginInstanceId,
        patch: JsonObject,
    ) -> Result<PluginInstance, PluginRepositoryError>;

    /// Merges `patch` into the metadata of `id`.
    async fn update_metadata(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
        id: PluginInstanceId,
        patch: JsonObject,
    ) -> Result<PluginInstance, PluginRepositoryError>;

    async fn put_object(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        actor_id: UserId,
        object: Put,
    ) -> Result<Object, PluginRepositoryError>;

    async fn get_object(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        key: CompositeKey,
    ) -> Result<Option<Object>, PluginRepositoryError>;

    async fn query_objects(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        query: Query,
    ) -> Result<ObjectPage, PluginRepositoryError>;

    async fn delete_object(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        key: CompositeKey,
    ) -> Result<Option<Object>, PluginRepositoryError>;

    /// Returns the resolved explicit access policy for `id`, walking inherited ancestors.
    async fn effective_policy(
        &self,
        tenant_id: TenantId,
        id: PluginInstanceId,
    ) -> Result<PluginPolicy, PluginRepositoryError>;

    /// Inserts or updates a plugin package in `tenant_id`'s catalog.
    async fn upsert_installed_plugin(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
        plugin: NewInstalledPlugin,
    ) -> Result<InstalledPlugin, PluginRepositoryError>;

    /// Returns an installed plugin package for `tenant_id` by package name if present.
    async fn get_installed_plugin(
        &self,
        tenant_id: TenantId,
        name: &PluginName,
    ) -> Result<Option<InstalledPlugin>, PluginRepositoryError>;

    /// Lists all installed plugin packages for `tenant_id`.
    async fn list_installed_plugins(
        &self,
        tenant_id: TenantId,
    ) -> Result<Vec<InstalledPlugin>, PluginRepositoryError>;

    /// Removes an installed plugin package from `tenant_id`'s catalog, returning the removed entry.
    async fn delete_installed_plugin(
        &self,
        tenant_id: TenantId,
        name: &PluginName,
    ) -> Result<Option<InstalledPlugin>, PluginRepositoryError>;

    /// Counts plugin instances in `tenant_id` referencing `name`.
    async fn count_instances_for_plugin(
        &self,
        tenant_id: TenantId,
        name: &PluginName,
    ) -> Result<u64, PluginRepositoryError>;

    /// Counts installed plugin records across all tenants and server defaults referencing `digest`.
    async fn count_installed_plugin_digest(
        &self,
        digest: &PluginDigest,
    ) -> Result<u64, PluginRepositoryError>;

    /// Inserts or updates a server-wide default plugin package.
    async fn upsert_default_plugin(
        &self,
        plugin: NewInstalledPlugin,
    ) -> Result<InstalledPlugin, PluginRepositoryError>;

    /// Returns a server-wide default plugin package by package name if present.
    async fn get_default_plugin(
        &self,
        name: &PluginName,
    ) -> Result<Option<InstalledPlugin>, PluginRepositoryError>;

    /// Lists all server-wide default plugin packages.
    async fn list_default_plugins(&self) -> Result<Vec<InstalledPlugin>, PluginRepositoryError>;

    /// Deletes a server-wide default plugin package by name, returning the removed entry.
    async fn delete_default_plugin(
        &self,
        name: &PluginName,
    ) -> Result<Option<InstalledPlugin>, PluginRepositoryError>;

    /// Counts plugin instances across all tenants referencing `name` without a tenant-specific override.
    async fn count_unoverridden_instances_for_default_plugin(
        &self,
        name: &PluginName,
    ) -> Result<u64, PluginRepositoryError>;

    /// Records or refreshes `last_referenced_at` for a content-addressed plugin archive blob.
    async fn touch_plugin_blob(
        &self,
        digest: &PluginDigest,
        now: DateTime<Utc>,
    ) -> Result<(), PluginRepositoryError>;

    /// Lists up to `limit` unreferenced plugin blob digests whose `last_referenced_at` precedes `cutoff`.
    async fn list_expired_unreferenced_plugin_blobs(
        &self,
        cutoff: DateTime<Utc>,
        limit: u64,
    ) -> Result<Vec<PluginDigest>, PluginRepositoryError>;

    /// Begins a transaction for locking and deleting expired unreferenced plugin blob records.
    async fn begin_blob_sweep_transaction(
        &self,
    ) -> Result<Box<dyn PluginBlobSweepTransaction>, PluginRepositoryError>;

    async fn begin_transaction(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
    ) -> Result<Box<dyn PluginRepositoryTransaction>, PluginRepositoryError>;
}

/// Interactive transaction scoped to a tenant and its acting user.
#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait PluginRepositoryTransaction: Send {
    /// Returns unordered facts for the inheritance chain or the complete subtree.
    async fn access(
        &mut self,
        id: PluginInstanceId,
        scope: AccessScope,
    ) -> Result<Vec<InstanceAccess>, PluginRepositoryError>;

    /// Returns unordered facts for `user_id` over the inheritance chain or complete subtree.
    async fn access_for_user(
        &mut self,
        user_id: UserId,
        id: PluginInstanceId,
        scope: AccessScope,
    ) -> Result<Vec<InstanceAccess>, PluginRepositoryError>;

    /// Fetches a user within the transaction's tenant.
    async fn get_user(&mut self, user_id: UserId) -> Result<Option<User>, PluginRepositoryError>;

    /// Queries users within the transaction's tenant using generic filters.
    async fn query_users(&mut self, query: UserQuery) -> Result<UserPage, PluginRepositoryError>;

    /// Returns the resolved explicit access policy for `id`, walking inherited ancestors.
    async fn effective_policy(
        &mut self,
        id: PluginInstanceId,
    ) -> Result<PluginPolicy, PluginRepositoryError>;

    /// Lists visible direct children of an authorized parent in creation and ID order.
    async fn list_children(
        &mut self,
        parent: PluginInstanceId,
        query: ChildQuery,
    ) -> Result<ChildPage, PluginRepositoryError>;

    /// Replaces the access policy and all grants for `id`.
    async fn update_access_policy(
        &mut self,
        id: PluginInstanceId,
        policy: PluginPolicy,
    ) -> Result<PluginInstance, PluginRepositoryError>;

    async fn create_instance(
        &mut self,
        instance: NewPluginInstance,
    ) -> Result<PluginInstance, PluginRepositoryError>;

    async fn get_instance(
        &mut self,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRepositoryError>;

    /// Deletes the instance and its descendants, returning the deleted instance.
    async fn delete_instance(
        &mut self,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRepositoryError>;

    /// Merges `patch` into the config of `id`.
    async fn update_config(
        &mut self,
        id: PluginInstanceId,
        patch: JsonObject,
    ) -> Result<PluginInstance, PluginRepositoryError>;

    /// Merges `patch` into the metadata of `id`.
    async fn update_metadata(
        &mut self,
        id: PluginInstanceId,
        patch: JsonObject,
    ) -> Result<PluginInstance, PluginRepositoryError>;

    async fn put_object(
        &mut self,
        instance_id: PluginInstanceId,
        object: Put,
    ) -> Result<Object, PluginRepositoryError>;

    async fn get_object(
        &mut self,
        instance_id: PluginInstanceId,
        key: CompositeKey,
    ) -> Result<Option<Object>, PluginRepositoryError>;

    async fn query_objects(
        &mut self,
        instance_id: PluginInstanceId,
        query: Query,
    ) -> Result<ObjectPage, PluginRepositoryError>;

    async fn delete_object(
        &mut self,
        instance_id: PluginInstanceId,
        key: CompositeKey,
    ) -> Result<Option<Object>, PluginRepositoryError>;

    async fn create_live_object(
        &mut self,
        new: NewLiveObject,
    ) -> Result<LiveObjectRecord, PluginRepositoryError>;

    async fn get_or_create_live_object(
        &mut self,
        new: NewNamedLiveObject,
    ) -> Result<(LiveObjectRecord, bool), PluginRepositoryError>;

    async fn get_live_object(
        &mut self,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectRecord>, PluginRepositoryError>;

    async fn get_live_object_by_name(
        &mut self,
        instance_id: PluginInstanceId,
        name: &LiveObjectName,
    ) -> Result<Option<LiveObjectRecord>, PluginRepositoryError>;

    async fn list_live_objects(
        &mut self,
        instance_id: PluginInstanceId,
        query: LiveObjectQuery,
    ) -> Result<LiveObjectPage, PluginRepositoryError>;

    async fn delete_live_object(
        &mut self,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectRecord>, PluginRepositoryError>;

    async fn load_live_object_state(
        &mut self,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectState>, PluginRepositoryError>;

    async fn append_live_object_update(
        &mut self,
        id: LiveObjectId,
        update_bytes: Vec<u8>,
    ) -> Result<LiveObjectUpdateRecord, PluginRepositoryError>;

    /// Creates an ACP session and optional initial event subscriptions inside this transaction.
    async fn create_acp_session(
        &mut self,
        session: NewAcpSession,
        subscriptions: Vec<NewAcpSessionSubscription>,
    ) -> Result<AcpSession, PluginRepositoryError>;

    /// Marks an in-flight idempotency record matching `lease_token` as completed inside this transaction.
    async fn complete_idempotency_key(
        &mut self,
        scope: &IdempotencyScope,
        lease_token: uuid::Uuid,
        response: IdempotencyResponse,
    ) -> Result<bool, PluginRepositoryError>;

    /// Enqueues durable background tasks inside this transaction.
    async fn enqueue_tasks(
        &mut self,
        tasks: Vec<crate::task::NewTask>,
    ) -> Result<Vec<crate::task::TaskId>, PluginRepositoryError>;

    /// Inserts or updates an installed plugin package for the transaction's tenant.
    async fn upsert_installed_plugin(
        &mut self,
        plugin: NewInstalledPlugin,
    ) -> Result<InstalledPlugin, PluginRepositoryError>;

    /// Returns an installed plugin package for the transaction's tenant by package name if present.
    async fn get_installed_plugin(
        &mut self,
        name: &PluginName,
    ) -> Result<Option<InstalledPlugin>, PluginRepositoryError>;

    /// Lists all installed plugin packages for the transaction's tenant.
    async fn list_installed_plugins(
        &mut self,
    ) -> Result<Vec<InstalledPlugin>, PluginRepositoryError>;

    /// Removes a tenant-specific installed plugin override from the transaction's tenant.
    async fn delete_installed_plugin(
        &mut self,
        name: &PluginName,
    ) -> Result<Option<InstalledPlugin>, PluginRepositoryError>;

    /// Returns a server-wide default plugin package by name if present.
    async fn get_default_plugin(
        &mut self,
        name: &PluginName,
    ) -> Result<Option<InstalledPlugin>, PluginRepositoryError>;

    /// Marks a server-wide default plugin package as disabled for the transaction's tenant.
    async fn disable_default_plugin(
        &mut self,
        name: &PluginName,
    ) -> Result<(), PluginRepositoryError>;

    /// Clears any disabled marker for `name` on the transaction's tenant.
    async fn enable_default_plugin(
        &mut self,
        name: &PluginName,
    ) -> Result<(), PluginRepositoryError>;

    /// Counts plugin instances in the transaction's tenant referencing `name`.
    async fn count_instances_for_plugin(
        &mut self,
        name: &PluginName,
    ) -> Result<u64, PluginRepositoryError>;

    /// Records or refreshes `last_referenced_at` for a content-addressed plugin archive blob.
    async fn touch_plugin_blob(
        &mut self,
        digest: &PluginDigest,
        now: DateTime<Utc>,
    ) -> Result<(), PluginRepositoryError>;

    /// Returns the transaction tenant's current root plugin instance, locking the tenant row when supported.
    async fn get_root_plugin_instance(&mut self)
    -> Result<PluginInstanceId, PluginRepositoryError>;

    /// Updates the transaction tenant's root plugin instance.
    async fn set_root_plugin_instance(
        &mut self,
        root_plugin_instance: PluginInstanceId,
    ) -> Result<(), PluginRepositoryError>;

    /// Commit the transaction.
    async fn commit(self: Box<Self>) -> Result<(), PluginRepositoryError>;

    /// Roll back the transaction.
    async fn rollback(self: Box<Self>) -> Result<(), PluginRepositoryError>;
}

/// Interactive transaction for locking and removing expired unreferenced plugin blob records.
#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait PluginBlobSweepTransaction: Send {
    /// Locks `digest` and returns true only if its `last_referenced_at` precedes `cutoff`
    /// and no installed plugin references it.
    async fn lock_expired_unreferenced(
        &mut self,
        digest: &PluginDigest,
        cutoff: DateTime<Utc>,
    ) -> Result<bool, PluginRepositoryError>;

    /// Deletes the `plugin_blobs` row for `digest`.
    async fn delete_blob_record(
        &mut self,
        digest: &PluginDigest,
    ) -> Result<(), PluginRepositoryError>;

    /// Commits the sweep transaction.
    async fn commit(self: Box<Self>) -> Result<(), PluginRepositoryError>;

    /// Rolls back the sweep transaction.
    async fn rollback(self: Box<Self>) -> Result<(), PluginRepositoryError>;
}

/// Applies an RFC 7386 object merge patch to `target` in place.
///
/// Null patch values remove the corresponding keys. Nested object patches merge
/// recursively; non-object values replace the entry.
pub fn merge_patch(target: &mut JsonObject, patch: &JsonObject) {
    for (key, value) in patch {
        if value.is_null() {
            target.remove(key);
        } else {
            let entry = target.entry(key.clone()).or_insert(serde_json::Value::Null);

            merge_patch_value(entry, value);
        }
    }
}

fn merge_patch_value(target: &mut serde_json::Value, patch: &serde_json::Value) {
    let Some(patch) = patch.as_object() else {
        *target = patch.clone();

        return;
    };

    let mut merged = target.as_object().cloned().unwrap_or_default();

    merge_patch(&mut merged, patch);

    *target = serde_json::Value::Object(merged);
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{JsonObject, merge_patch};

    fn object(value: serde_json::Value) -> JsonObject {
        value.as_object().cloned().expect("JSON object")
    }

    #[test]
    fn merges_nested_objects_and_replaces_scalars() {
        let mut target = object(json!({
            "theme": "dark",
            "limits": { "max": 10, "soft": 5 },
        }));

        let patch = object(json!({
            "theme": "light",
            "limits": { "max": 20 },
        }));

        merge_patch(&mut target, &patch);

        assert_eq!(
            target,
            object(json!({
                "theme": "light",
                "limits": { "max": 20, "soft": 5 },
            }))
        );
    }

    #[test]
    fn removes_keys_marked_with_null() {
        let mut target = object(json!({ "flags": { "a": true }, "keep": 1 }));
        let patch = object(json!({ "flags": null }));

        merge_patch(&mut target, &patch);

        assert_eq!(target, object(json!({ "keep": 1 })));
    }

    #[test]
    fn replaces_arrays_and_adds_missing_keys() {
        let mut target = object(json!({ "items": [1, 2, 3] }));
        let patch = object(json!({ "items": [9], "added": true }));

        merge_patch(&mut target, &patch);

        assert_eq!(target, object(json!({ "items": [9], "added": true })));
    }
}
