use std::{num::NonZeroU16, sync::Arc};

use canopy_plugin_cache::{InvalidName, InvalidVersion, PluginIdentity, PluginName, PluginVersion};
use canopy_protocol::{
    AcpEventSubscription, ChildCursor, ChildPage, ChildQuery, CollectionKey, CompositeKey,
    Direction, NewAgentSession, NewPluginInstance, ObjectCursor, ObjectPage, PluginInstance,
    PluginInstanceId, PluginPolicy, RangeFilter, RangeKey, StorageKeyError, UserId,
};
use canopy_server_repositories::plugin::{Object, Put, Query};
use canopy_services::rpc::{CanopyPluginRuntime, PluginRuntimeError};
use wasmtime::component::{Accessor, HasSelf};

use crate::{ExecutionState, canopy::server_plugin::plugin_runtime_service as bindings};

impl From<PluginRuntimeError> for bindings::RuntimeError {
    fn from(error: PluginRuntimeError) -> Self {
        match error {
            PluginRuntimeError::InvalidArgument(message) => Self::InvalidArgument(message),
            PluginRuntimeError::Engine(error) => Self::Engine(error.to_string()),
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

impl From<CompositeKey> for bindings::CompositeKey {
    fn from(key: CompositeKey) -> Self {
        Self {
            collection_key: key.collection_key.into(),
            range_key: key.range_key.map(Into::into),
        }
    }
}

impl TryFrom<bindings::CompositeKey> for CompositeKey {
    type Error = bindings::RuntimeError;

    fn try_from(key: bindings::CompositeKey) -> Result<Self, Self::Error> {
        Ok(Self {
            collection_key: CollectionKey::try_from(key.collection_key)?,
            range_key: key.range_key.map(RangeKey::try_from).transpose()?,
        })
    }
}

impl TryFrom<bindings::Put> for Put {
    type Error = bindings::RuntimeError;

    fn try_from(put: bindings::Put) -> Result<Self, Self::Error> {
        Ok(Self {
            key: CompositeKey::try_from(put.key)?,
            value: serde_json::from_str(&put.value)?,
        })
    }
}

impl From<Object> for bindings::Object {
    fn from(object: Object) -> Self {
        Self {
            key: object.key.into(),
            revision: object.revision,
            created_at: object.created_at.to_rfc3339(),
            updated_at: object.updated_at.map(|ts| ts.to_rfc3339()),
            created_by: object.created_by.to_string(),
            updated_by: object.updated_by.to_string(),
            value: object.value.to_string(),
        }
    }
}

impl From<bindings::Direction> for Direction {
    fn from(direction: bindings::Direction) -> Self {
        match direction {
            bindings::Direction::Asc => Self::Asc,
            bindings::Direction::Desc => Self::Desc,
        }
    }
}

impl TryFrom<bindings::RangeFilter> for RangeFilter {
    type Error = bindings::RuntimeError;

    fn try_from(range: bindings::RangeFilter) -> Result<Self, Self::Error> {
        Ok(Self {
            start: range.start.map(RangeKey::try_from).transpose()?,
            end: range.end.map(RangeKey::try_from).transpose()?,
        })
    }
}

impl From<ObjectCursor> for bindings::ObjectCursor {
    fn from(cursor: ObjectCursor) -> Self {
        Self {
            range_key: cursor.range_key.map(Into::into),
        }
    }
}

impl TryFrom<bindings::ObjectCursor> for ObjectCursor {
    type Error = bindings::RuntimeError;

    fn try_from(cursor: bindings::ObjectCursor) -> Result<Self, Self::Error> {
        Ok(Self {
            range_key: cursor.range_key.map(RangeKey::try_from).transpose()?,
        })
    }
}

impl TryFrom<bindings::Query> for Query {
    type Error = bindings::RuntimeError;

    fn try_from(query: bindings::Query) -> Result<Self, Self::Error> {
        let limit = NonZeroU16::new(query.limit).ok_or_else(|| {
            bindings::RuntimeError::InvalidArgument("query limit must be positive".to_owned())
        })?;

        Ok(Self {
            collection_key: CollectionKey::try_from(query.collection_key)?,
            range: query.range.map(RangeFilter::try_from).transpose()?,
            after: query.after.map(ObjectCursor::try_from).transpose()?,
            limit,
            direction: query.direction.into(),
        })
    }
}

impl From<ObjectPage> for bindings::ObjectPage {
    fn from(page: ObjectPage) -> Self {
        Self {
            objects: page.objects.into_iter().map(Into::into).collect(),
            next: page.next.map(Into::into),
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

    fn try_from(identity: bindings::PluginIdentity) -> Result<Self, Self::Error> {
        Ok(Self::new(
            PluginName::new(identity.name)?,
            PluginVersion::new(identity.version)?,
        ))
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

impl From<ChildCursor> for bindings::ChildCursor {
    fn from(cursor: ChildCursor) -> Self {
        Self {
            created_at: cursor.created_at.to_rfc3339(),
            id: cursor.id.to_string(),
        }
    }
}

impl TryFrom<bindings::ChildCursor> for ChildCursor {
    type Error = bindings::RuntimeError;

    fn try_from(cursor: bindings::ChildCursor) -> Result<Self, Self::Error> {
        let created_at = chrono::DateTime::parse_from_rfc3339(&cursor.created_at)
            .map_err(|error| bindings::RuntimeError::InvalidArgument(error.to_string()))?
            .with_timezone(&chrono::Utc);

        let id = cursor.id.parse::<PluginInstanceId>()?;

        Ok(Self { created_at, id })
    }
}

impl TryFrom<bindings::ChildQuery> for ChildQuery {
    type Error = bindings::RuntimeError;

    fn try_from(query: bindings::ChildQuery) -> Result<Self, Self::Error> {
        let limit = NonZeroU16::new(query.limit).ok_or_else(|| {
            bindings::RuntimeError::InvalidArgument("child query limit must be positive".to_owned())
        })?;

        Ok(Self {
            plugin: query.plugin.map(PluginIdentity::try_from).transpose()?,
            after: query.after.map(ChildCursor::try_from).transpose()?,
            limit,
        })
    }
}

impl From<ChildPage> for bindings::ChildPage {
    fn from(page: ChildPage) -> Self {
        Self {
            children: page.children.into_iter().map(Into::into).collect(),
            next: page.next.map(Into::into),
        }
    }
}

impl TryFrom<bindings::AccessPolicy> for PluginPolicy {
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

fn runtime_port(
    accessor: &Accessor<ExecutionState, HasSelf<ExecutionState>>,
) -> Result<Arc<dyn CanopyPluginRuntime>, bindings::RuntimeError> {
    accessor.with(|mut access| {
        access.get().runtime.clone().ok_or_else(|| {
            bindings::RuntimeError::Engine(
                "plugin runtime service is unavailable during describe".to_owned(),
            )
        })
    })
}

impl bindings::Host for ExecutionState {}

impl TryFrom<bindings::EventSubscription> for AcpEventSubscription {
    type Error = bindings::RuntimeError;

    fn try_from(sub: bindings::EventSubscription) -> Result<Self, Self::Error> {
        let filter = sub
            .filter
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?;

        Ok(Self {
            event_name: sub.event_name,
            filter,
        })
    }
}

impl TryFrom<bindings::NewAgentSession> for NewAgentSession {
    type Error = bindings::RuntimeError;

    fn try_from(session: bindings::NewAgentSession) -> Result<Self, Self::Error> {
        let agent_id = session.agent_id.parse::<UserId>()?;

        let context = session
            .context
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?;

        let subscriptions = session
            .subscriptions
            .into_iter()
            .map(TryInto::try_into)
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Self {
            agent_id,
            prompt: session.prompt,
            context,
            subscriptions,
        })
    }
}

impl bindings::HostWithStore<ExecutionState> for HasSelf<ExecutionState> {
    async fn put_object(
        accessor: &Accessor<ExecutionState, Self>,
        object: bindings::Put,
    ) -> wasmtime::Result<Result<bindings::Object, bindings::RuntimeError>> {
        let put = match Put::try_from(object) {
            Ok(put) => put,
            Err(error) => return Ok(Err(error)),
        };

        let runtime = match runtime_port(accessor) {
            Ok(runtime) => runtime,
            Err(error) => return Ok(Err(error)),
        };

        Ok(runtime
            .put_object(put)
            .await
            .map(Into::into)
            .map_err(Into::into))
    }

    async fn get_object(
        accessor: &Accessor<ExecutionState, Self>,
        key: bindings::CompositeKey,
    ) -> wasmtime::Result<Result<Option<bindings::Object>, bindings::RuntimeError>> {
        let key = match CompositeKey::try_from(key) {
            Ok(key) => key,
            Err(error) => return Ok(Err(error)),
        };

        let runtime = match runtime_port(accessor) {
            Ok(runtime) => runtime,
            Err(error) => return Ok(Err(error)),
        };

        Ok(runtime
            .get_object(key)
            .await
            .map(|object| object.map(Into::into))
            .map_err(Into::into))
    }

    async fn query_objects(
        accessor: &Accessor<ExecutionState, Self>,
        query: bindings::Query,
    ) -> wasmtime::Result<Result<bindings::ObjectPage, bindings::RuntimeError>> {
        let query = match Query::try_from(query) {
            Ok(query) => query,
            Err(error) => return Ok(Err(error)),
        };

        let runtime = match runtime_port(accessor) {
            Ok(runtime) => runtime,
            Err(error) => return Ok(Err(error)),
        };

        Ok(runtime
            .query_objects(query)
            .await
            .map(Into::into)
            .map_err(Into::into))
    }

    async fn delete_object(
        accessor: &Accessor<ExecutionState, Self>,
        key: bindings::CompositeKey,
    ) -> wasmtime::Result<Result<Option<bindings::Object>, bindings::RuntimeError>> {
        let key = match CompositeKey::try_from(key) {
            Ok(key) => key,
            Err(error) => return Ok(Err(error)),
        };

        let runtime = match runtime_port(accessor) {
            Ok(runtime) => runtime,
            Err(error) => return Ok(Err(error)),
        };

        Ok(runtime
            .delete_object(key)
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

        let runtime = match runtime_port(accessor) {
            Ok(runtime) => runtime,
            Err(error) => return Ok(Err(error)),
        };

        let new_instance = NewPluginInstance {
            plugin,
            parent: None,
            config,
            metadata,
        };

        Ok(runtime
            .create_instance(new_instance)
            .await
            .map(Into::into)
            .map_err(Into::into))
    }

    async fn list_children(
        accessor: &Accessor<ExecutionState, Self>,
        request: bindings::ChildQuery,
    ) -> wasmtime::Result<Result<bindings::ChildPage, bindings::RuntimeError>> {
        let query = match ChildQuery::try_from(request) {
            Ok(query) => query,
            Err(error) => return Ok(Err(error)),
        };

        let runtime = match runtime_port(accessor) {
            Ok(runtime) => runtime,
            Err(error) => return Ok(Err(error)),
        };

        Ok(runtime
            .list_children(query)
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

        let runtime = match runtime_port(accessor) {
            Ok(runtime) => runtime,
            Err(error) => return Ok(Err(error)),
        };

        Ok(runtime
            .get_child_instance(id)
            .await
            .map(|instance| instance.map(Into::into))
            .map_err(Into::into))
    }

    async fn delete_child_instance(
        accessor: &Accessor<ExecutionState, Self>,
        id: String,
    ) -> wasmtime::Result<Result<Option<bindings::PluginInstance>, bindings::RuntimeError>> {
        let id = match id.parse::<PluginInstanceId>() {
            Ok(id) => id,
            Err(error) => return Ok(Err(error.into())),
        };

        let runtime = match runtime_port(accessor) {
            Ok(runtime) => runtime,
            Err(error) => return Ok(Err(error)),
        };

        Ok(runtime
            .delete_child_instance(id)
            .await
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

        let runtime = match runtime_port(accessor) {
            Ok(runtime) => runtime,
            Err(error) => return Ok(Err(error)),
        };

        Ok(runtime
            .update_metadata(patch)
            .await
            .map(Into::into)
            .map_err(Into::into))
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

        let runtime = match runtime_port(accessor) {
            Ok(runtime) => runtime,
            Err(error) => return Ok(Err(error)),
        };

        Ok(runtime
            .update_child_config(id, patch)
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

        let policy = match PluginPolicy::try_from(policy) {
            Ok(policy) => policy,
            Err(error) => return Ok(Err(error)),
        };

        let runtime = match runtime_port(accessor) {
            Ok(runtime) => runtime,
            Err(error) => return Ok(Err(error)),
        };

        Ok(runtime
            .update_child_access_policy(id, policy)
            .await
            .map(Into::into)
            .map_err(Into::into))
    }

    async fn create_agent_session(
        accessor: &Accessor<ExecutionState, Self>,
        session: bindings::NewAgentSession,
    ) -> wasmtime::Result<Result<String, bindings::RuntimeError>> {
        let request = match NewAgentSession::try_from(session) {
            Ok(request) => request,
            Err(error) => return Ok(Err(error)),
        };

        let runtime = match runtime_port(accessor) {
            Ok(runtime) => runtime,
            Err(error) => return Ok(Err(error)),
        };

        Ok(runtime
            .create_agent_session(request)
            .await
            .map(|id| id.to_string())
            .map_err(Into::into))
    }
}
