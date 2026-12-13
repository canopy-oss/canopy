use std::num::NonZeroU16;

use canopy_plugin_cache::{InvalidName, InvalidVersion, PluginIdentity, PluginName, PluginVersion};
use canopy_server_repositories::plugin::{
    self as repository, CollectionKey, NewPluginInstance, PluginInstance, PluginInstanceId,
    PluginRepositoryError, RangeKey, StorageKeyError,
};
use wasmtime::component::{Accessor, HasSelf};

use super::{ExecutionState, canopy::server_plugin::plugin_runtime_service as bindings};

impl From<PluginRepositoryError> for bindings::RuntimeError {
    fn from(error: PluginRepositoryError) -> Self {
        match error {
            repository::PluginRepositoryError::NotFound => {
                Self::InvalidArgument("plugin instance not found".to_owned())
            }
            repository::PluginRepositoryError::InvalidRequest(error) => {
                Self::InvalidArgument(error.to_string())
            }
            other => Self::Engine(other.to_string()),
        }
    }
}

impl From<StorageKeyError> for bindings::RuntimeError {
    fn from(error: StorageKeyError) -> Self {
        Self::InvalidArgument(error.to_string())
    }
}

impl From<InvalidName> for bindings::RuntimeError {
    fn from(error: InvalidName) -> Self {
        Self::InvalidArgument(error.to_string())
    }
}

impl From<InvalidVersion> for bindings::RuntimeError {
    fn from(error: InvalidVersion) -> Self {
        Self::InvalidArgument(error.to_string())
    }
}

impl From<serde_json::Error> for bindings::RuntimeError {
    fn from(error: serde_json::Error) -> Self {
        Self::InvalidArgument(error.to_string())
    }
}

impl From<uuid::Error> for bindings::RuntimeError {
    fn from(error: uuid::Error) -> Self {
        Self::InvalidArgument(error.to_string())
    }
}

impl From<repository::CompositeKey> for bindings::CompositeKey {
    fn from(key: repository::CompositeKey) -> Self {
        Self {
            collection_key: key.collection_key.into(),
            range_key: key.range_key.map(Into::into),
        }
    }
}

impl TryFrom<bindings::CompositeKey> for repository::CompositeKey {
    type Error = bindings::RuntimeError;

    fn try_from(key: bindings::CompositeKey) -> Result<Self, Self::Error> {
        let collection_key = CollectionKey::try_from(key.collection_key)?;
        let range_key = key.range_key.map(RangeKey::try_from).transpose()?;

        Ok(Self {
            collection_key,
            range_key,
        })
    }
}

impl TryFrom<bindings::Put> for repository::Put {
    type Error = bindings::RuntimeError;

    fn try_from(object: bindings::Put) -> Result<Self, Self::Error> {
        let key = object.key.try_into()?;
        let value = serde_json::from_str(&object.value)?;

        Ok(Self { key, value })
    }
}

impl From<bindings::Direction> for repository::Direction {
    fn from(direction: bindings::Direction) -> Self {
        match direction {
            bindings::Direction::Asc => Self::Asc,
            bindings::Direction::Desc => Self::Desc,
        }
    }
}

impl TryFrom<bindings::RangeFilter> for repository::RangeFilter {
    type Error = bindings::RuntimeError;

    fn try_from(range: bindings::RangeFilter) -> Result<Self, Self::Error> {
        let start = range.start.map(RangeKey::try_from).transpose()?;
        let end = range.end.map(RangeKey::try_from).transpose()?;

        Ok(Self { start, end })
    }
}

fn page_limit(limit: u16) -> Result<NonZeroU16, bindings::RuntimeError> {
    NonZeroU16::new(limit).ok_or_else(|| {
        bindings::RuntimeError::InvalidArgument("page limit must be positive".into())
    })
}

impl TryFrom<bindings::ObjectCursor> for repository::ObjectCursor {
    type Error = bindings::RuntimeError;

    fn try_from(cursor: bindings::ObjectCursor) -> Result<Self, Self::Error> {
        Ok(Self {
            range_key: cursor.range_key.map(RangeKey::try_from).transpose()?,
        })
    }
}

impl TryFrom<bindings::Query> for repository::Query {
    type Error = bindings::RuntimeError;

    fn try_from(query: bindings::Query) -> Result<Self, Self::Error> {
        let collection_key = CollectionKey::try_from(query.collection_key)?;
        let range = query.range.map(TryInto::try_into).transpose()?;

        Ok(Self {
            collection_key,
            range,
            after: query.after.map(TryInto::try_into).transpose()?,
            limit: page_limit(query.limit)?,
            direction: query.direction.into(),
        })
    }
}

impl From<repository::ObjectPage> for bindings::ObjectPage {
    fn from(page: repository::ObjectPage) -> Self {
        Self {
            objects: page.objects.into_iter().map(Into::into).collect(),
            next: page.next.map(|cursor| bindings::ObjectCursor {
                range_key: cursor.range_key.map(Into::into),
            }),
        }
    }
}

impl From<repository::Object> for bindings::Object {
    fn from(object: repository::Object) -> Self {
        Self {
            key: object.key.into(),
            revision: object.revision,
            created_at: object.created_at.to_rfc3339(),
            updated_at: object.updated_at.map(|time| time.to_rfc3339()),
            created_by: object.created_by.to_string(),
            updated_by: object.updated_by.to_string(),
            value: object.value.to_string(),
        }
    }
}

impl From<PluginIdentity> for bindings::PluginIdentity {
    fn from(identity: PluginIdentity) -> Self {
        Self {
            name: identity.name.to_string(),
            version: identity.version.to_string(),
        }
    }
}

impl TryFrom<bindings::PluginIdentity> for PluginIdentity {
    type Error = bindings::RuntimeError;

    fn try_from(plugin: bindings::PluginIdentity) -> Result<Self, Self::Error> {
        let name = plugin.name.parse::<PluginName>()?;
        let version = plugin.version.parse::<PluginVersion>()?;

        Ok(Self { name, version })
    }
}

impl From<PluginInstance> for bindings::PluginInstance {
    fn from(instance: PluginInstance) -> Self {
        Self {
            id: instance.id.to_string(),
            plugin: instance.identity.into(),
            parent: instance.parent.map(|id| id.to_string()),
            config: serde_json::Value::Object(instance.config).to_string(),
            metadata: serde_json::Value::Object(instance.metadata).to_string(),
            created_at: instance.created_at.to_rfc3339(),
            updated_at: instance.updated_at.to_rfc3339(),
            created_by: instance.created_by.to_string(),
            updated_by: instance.updated_by.to_string(),
        }
    }
}

impl TryFrom<bindings::ChildCursor> for repository::ChildCursor {
    type Error = bindings::RuntimeError;

    fn try_from(cursor: bindings::ChildCursor) -> Result<Self, Self::Error> {
        let created_at = cursor
            .created_at
            .parse()
            .map_err(|_| Self::Error::InvalidArgument("invalid child cursor timestamp".into()))?;

        Ok(Self {
            created_at,
            id: cursor.id.parse()?,
        })
    }
}

impl TryFrom<bindings::ChildQuery> for repository::ChildQuery {
    type Error = bindings::RuntimeError;

    fn try_from(query: bindings::ChildQuery) -> Result<Self, Self::Error> {
        Ok(Self {
            plugin: query.plugin.map(TryInto::try_into).transpose()?,
            after: query.after.map(TryInto::try_into).transpose()?,
            limit: page_limit(query.limit)?,
        })
    }
}

impl From<repository::ChildPage> for bindings::ChildPage {
    fn from(page: repository::ChildPage) -> Self {
        Self {
            children: page.children.into_iter().map(Into::into).collect(),
            next: page.next.map(|cursor| bindings::ChildCursor {
                created_at: cursor.created_at.to_rfc3339(),
                id: cursor.id.to_string(),
            }),
        }
    }
}

impl TryFrom<bindings::AccessPolicy> for repository::PluginPolicy {
    type Error = bindings::RuntimeError;

    fn try_from(policy: bindings::AccessPolicy) -> Result<Self, Self::Error> {
        match policy {
            bindings::AccessPolicy::Inherited => Ok(Self::Inherited),
            bindings::AccessPolicy::Public => Ok(Self::Public),
            bindings::AccessPolicy::Membership(membership) => {
                let users = membership
                    .users
                    .into_iter()
                    .map(|id| id.parse())
                    .collect::<Result<Vec<_>, _>>()?;

                let groups = membership
                    .groups
                    .into_iter()
                    .map(|id| id.parse())
                    .collect::<Result<Vec<_>, _>>()?;

                Ok(Self::Membership { users, groups })
            }
        }
    }
}

impl bindings::Host for ExecutionState {}

/// Returns a visible direct child of `caller`.
pub(super) async fn direct_child(
    transaction: &mut Box<dyn repository::PluginRepositoryTransaction>,
    caller: PluginInstanceId,
    target: PluginInstanceId,
) -> Result<Option<PluginInstance>, bindings::RuntimeError> {
    let instance = transaction
        .get_instance(target)
        .await
        .map_err(bindings::RuntimeError::from)?;

    let Some(instance) = instance.filter(|instance| instance.parent == Some(caller)) else {
        return Ok(None);
    };

    let path = transaction
        .access(target, repository::AccessScope::Ancestors)
        .await?;

    Ok(crate::authz::AuthorizationService::evaluate_access(
        &path,
        repository::AccessScope::Ancestors,
    )
    .is_ok()
    .then_some(instance))
}

pub(super) fn not_found() -> bindings::RuntimeError {
    PluginRepositoryError::NotFound.into()
}

impl bindings::HostWithStore<ExecutionState> for HasSelf<ExecutionState> {
    async fn put_object(
        accessor: &Accessor<ExecutionState, Self>,
        object: bindings::Put,
    ) -> wasmtime::Result<Result<bindings::Object, bindings::RuntimeError>> {
        let put = match repository::Put::try_from(object) {
            Ok(put) => put,
            Err(error) => return Ok(Err(error)),
        };

        let (transaction, instance_id) = accessor.with(|mut access| {
            let state = access.get();

            (state.transaction.clone(), state.instance_id)
        });

        Ok(transaction
            .lock()
            .await
            .put_object(instance_id, put)
            .await
            .map(Into::into)
            .map_err(Into::into))
    }

    async fn get_object(
        accessor: &Accessor<ExecutionState, Self>,
        key: bindings::CompositeKey,
    ) -> wasmtime::Result<Result<Option<bindings::Object>, bindings::RuntimeError>> {
        let key = match repository::CompositeKey::try_from(key) {
            Ok(key) => key,
            Err(error) => return Ok(Err(error)),
        };

        let (transaction, instance_id) = accessor.with(|mut access| {
            let state = access.get();

            (state.transaction.clone(), state.instance_id)
        });

        Ok(transaction
            .lock()
            .await
            .get_object(instance_id, key)
            .await
            .map(|object| object.map(Into::into))
            .map_err(Into::into))
    }

    async fn query_objects(
        accessor: &Accessor<ExecutionState, Self>,
        query: bindings::Query,
    ) -> wasmtime::Result<Result<bindings::ObjectPage, bindings::RuntimeError>> {
        let query = match repository::Query::try_from(query) {
            Ok(query) => query,
            Err(error) => return Ok(Err(error)),
        };

        let (transaction, instance_id) = accessor.with(|mut access| {
            let state = access.get();

            (state.transaction.clone(), state.instance_id)
        });

        Ok(transaction
            .lock()
            .await
            .query_objects(instance_id, query)
            .await
            .map(Into::into)
            .map_err(Into::into))
    }

    async fn delete_object(
        accessor: &Accessor<ExecutionState, Self>,
        key: bindings::CompositeKey,
    ) -> wasmtime::Result<Result<Option<bindings::Object>, bindings::RuntimeError>> {
        let key = match repository::CompositeKey::try_from(key) {
            Ok(key) => key,
            Err(error) => return Ok(Err(error)),
        };

        let (transaction, instance_id) = accessor.with(|mut access| {
            let state = access.get();

            (state.transaction.clone(), state.instance_id)
        });

        Ok(transaction
            .lock()
            .await
            .delete_object(instance_id, key)
            .await
            .map(|object| object.map(Into::into))
            .map_err(Into::into))
    }

    async fn create_instance(
        accessor: &Accessor<ExecutionState, Self>,
        instance: bindings::NewPluginInstance,
    ) -> wasmtime::Result<Result<bindings::PluginInstance, bindings::RuntimeError>> {
        let plugin = match PluginIdentity::try_from(instance.plugin) {
            Ok(plugin) => plugin,
            Err(error) => return Ok(Err(error)),
        };

        let config = match serde_json::from_str(&instance.config) {
            Ok(config) => config,
            Err(error) => return Ok(Err(error.into())),
        };

        let metadata = match serde_json::from_str(&instance.metadata) {
            Ok(metadata) => metadata,
            Err(error) => return Ok(Err(error.into())),
        };

        let (transaction, parent) = accessor.with(|mut access| {
            let state = access.get();

            (state.transaction.clone(), state.instance_id)
        });

        let created = transaction
            .lock()
            .await
            .create_instance(NewPluginInstance {
                plugin,
                parent: Some(parent),
                config,
                metadata,
            })
            .await;

        Ok(created.map(Into::into).map_err(Into::into))
    }

    async fn list_children(
        accessor: &Accessor<ExecutionState, Self>,
        request: bindings::ChildQuery,
    ) -> wasmtime::Result<Result<bindings::ChildPage, bindings::RuntimeError>> {
        let query = match repository::ChildQuery::try_from(request) {
            Ok(query) => query,
            Err(error) => return Ok(Err(error)),
        };

        let (transaction, parent) = accessor.with(|mut access| {
            let state = access.get();

            (state.transaction.clone(), state.instance_id)
        });

        Ok(transaction
            .lock()
            .await
            .list_children(parent, query)
            .await
            .map(Into::into)
            .map_err(Into::into))
    }

    async fn get_child_instance(
        accessor: &Accessor<ExecutionState, Self>,
        id: String,
    ) -> wasmtime::Result<Result<Option<bindings::PluginInstance>, bindings::RuntimeError>> {
        let id = match id.parse::<PluginInstanceId>() {
            Ok(id) => id,
            Err(error) => return Ok(Err(error.into())),
        };

        let (transaction, caller) = accessor.with(|mut access| {
            let state = access.get();

            (state.transaction.clone(), state.instance_id)
        });

        let mut transaction = transaction.lock().await;

        Ok(direct_child(&mut transaction, caller, id)
            .await
            .map(|instance| instance.map(Into::into)))
    }

    async fn delete_child_instance(
        accessor: &Accessor<ExecutionState, Self>,
        id: String,
    ) -> wasmtime::Result<Result<Option<bindings::PluginInstance>, bindings::RuntimeError>> {
        let id = match id.parse::<PluginInstanceId>() {
            Ok(id) => id,
            Err(error) => return Ok(Err(error.into())),
        };

        let (transaction, caller) = accessor.with(|mut access| {
            let state = access.get();

            (state.transaction.clone(), state.instance_id)
        });

        let mut transaction = transaction.lock().await;

        match direct_child(&mut transaction, caller, id).await {
            Ok(Some(_)) => {}
            Ok(None) => return Ok(Err(not_found())),
            Err(error) => return Ok(Err(error)),
        }

        let subtree = match transaction
            .access(id, repository::AccessScope::Subtree)
            .await
        {
            Ok(subtree) => subtree,
            Err(error) => return Ok(Err(error.into())),
        };

        if crate::authz::AuthorizationService::evaluate_access(
            &subtree,
            repository::AccessScope::Subtree,
        )
        .is_err()
        {
            return Ok(Err(not_found()));
        }

        let deleted = transaction.delete_instance(id).await;

        Ok(deleted
            .map(|instance| instance.map(Into::into))
            .map_err(Into::into))
    }

    async fn update_metadata(
        accessor: &Accessor<ExecutionState, Self>,
        patch: String,
    ) -> wasmtime::Result<Result<bindings::PluginInstance, bindings::RuntimeError>> {
        let patch = match serde_json::from_str(&patch) {
            Ok(patch) => patch,
            Err(error) => return Ok(Err(error.into())),
        };

        let (transaction, instance_id) = accessor.with(|mut access| {
            let state = access.get();

            (state.transaction.clone(), state.instance_id)
        });

        let updated = transaction
            .lock()
            .await
            .update_metadata(instance_id, patch)
            .await;

        Ok(updated.map(Into::into).map_err(Into::into))
    }

    async fn update_child_config(
        accessor: &Accessor<ExecutionState, Self>,
        id: String,
        patch: String,
    ) -> wasmtime::Result<Result<bindings::PluginInstance, bindings::RuntimeError>> {
        let id = match id.parse::<PluginInstanceId>() {
            Ok(id) => id,
            Err(error) => return Ok(Err(error.into())),
        };

        let patch = match serde_json::from_str(&patch) {
            Ok(patch) => patch,
            Err(error) => return Ok(Err(error.into())),
        };

        let (transaction, caller) = accessor.with(|mut access| {
            let state = access.get();

            (state.transaction.clone(), state.instance_id)
        });

        let mut transaction = transaction.lock().await;

        match direct_child(&mut transaction, caller, id).await {
            Ok(Some(_)) => {}
            Ok(None) => return Ok(Err(not_found())),
            Err(error) => return Ok(Err(error)),
        }

        Ok(transaction
            .update_config(id, patch)
            .await
            .map(Into::into)
            .map_err(Into::into))
    }

    async fn update_child_access_policy(
        accessor: &Accessor<ExecutionState, Self>,
        id: String,
        policy: bindings::AccessPolicy,
    ) -> wasmtime::Result<Result<bindings::PluginInstance, bindings::RuntimeError>> {
        let id = match id.parse::<PluginInstanceId>() {
            Ok(id) => id,
            Err(error) => return Ok(Err(error.into())),
        };

        let policy = match repository::PluginPolicy::try_from(policy) {
            Ok(policy) => policy,
            Err(error) => return Ok(Err(error)),
        };

        let (transaction, caller) = accessor.with(|mut access| {
            let state = access.get();

            (state.transaction.clone(), state.instance_id)
        });

        let mut transaction = transaction.lock().await;

        match direct_child(&mut transaction, caller, id).await {
            Ok(Some(_)) => {}
            Ok(None) => return Ok(Err(not_found())),
            Err(error) => return Ok(Err(error)),
        }

        Ok(transaction
            .update_access_policy(id, policy)
            .await
            .map(Into::into)
            .map_err(Into::into))
    }
}
