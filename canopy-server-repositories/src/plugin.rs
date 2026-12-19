use std::fmt::Display;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

pub use canopy_protocol::{
    ChildCursor, ChildPage, ChildQuery, CollectionKey, CompositeKey, Direction, GroupId,
    JsonObject, NewPluginInstance, ObjectCursor, ObjectPage, ObjectQuery as Query, PluginIdentity,
    PluginInstance, PluginInstanceId, PluginName, PluginPolicy, PluginVersion, RangeFilter,
    RangeKey, StorageKeyError, StoredObject,
};

pub type Object = StoredObject<serde_json::Value>;

use crate::{
    acp_session::{AcpSession, NewAcpSession, NewAcpSessionSubscription},
    tenant::TenantId,
    users::{User, UserId},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OciArtifactRef {
    pub repository: String,
    pub path: String,
    pub digest: Option<String>,
    pub tag: Option<String>,
}

impl Display for OciArtifactRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_fmt(format_args!("{}/{}", self.repository, self.path))?;

        if let Some(ref tag) = self.tag {
            f.write_fmt(format_args!(":{}", tag))?;
        }

        if let Some(ref digest) = self.digest {
            f.write_fmt(format_args!("@{}", digest))?;
        }

        Ok(())
    }
}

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

pub struct Put {
    pub key: CompositeKey,
    pub value: serde_json::Value,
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

    /// Creates an ACP session and optional initial event subscriptions inside this transaction.
    async fn create_acp_session(
        &mut self,
        session: NewAcpSession,
        subscriptions: Vec<NewAcpSessionSubscription>,
    ) -> Result<AcpSession, PluginRepositoryError>;

    /// Commit the transaction.
    async fn commit(self: Box<Self>) -> Result<(), PluginRepositoryError>;

    /// Roll back the transaction.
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
