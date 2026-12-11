use canopy_plugin_cache::{InvalidName, InvalidVersion, PluginIdentity, PluginName, PluginVersion};
use canopy_server_repositories::plugin::{
    self as repository, CollectionKey, NewPluginInstance, PluginInstance, PluginInstanceId,
    PluginRepositoryError, RangeKey, StorageKeyError,
};
use wasmtime::component::{Accessor, HasSelf};

use super::{ExecutionState, canopy::server_plugin::plugin_runtime_service as bindings};

impl From<PluginRepositoryError> for bindings::RuntimeError {
    fn from(error: PluginRepositoryError) -> Self {
        Self::Engine(error.to_string())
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

impl TryFrom<bindings::Query> for repository::Query {
    type Error = bindings::RuntimeError;

    fn try_from(query: bindings::Query) -> Result<Self, Self::Error> {
        let collection_key = CollectionKey::try_from(query.collection_key)?;
        let range = query.range.map(TryInto::try_into).transpose()?;

        Ok(Self {
            collection_key,
            range,
            limit: query.limit,
            direction: query.direction.into(),
        })
    }
}

impl From<repository::Object> for bindings::Object {
    fn from(object: repository::Object) -> Self {
        Self {
            key: object.key.into(),
            revision: object.revision,
            created_at: object.created_at.to_rfc3339(),
            updated_at: object.updated_at.map(|time| time.to_rfc3339()),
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
            config: instance.config.to_string(),
            created_at: instance.created_at.to_rfc3339(),
            updated_at: instance.updated_at.to_rfc3339(),
        }
    }
}

impl bindings::Host for ExecutionState {}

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
            .get_object(instance_id, key)
            .await
            .map(|object| object.map(Into::into))
            .map_err(Into::into))
    }

    async fn query_objects(
        accessor: &Accessor<ExecutionState, Self>,
        query: bindings::Query,
    ) -> wasmtime::Result<Result<Vec<bindings::Object>, bindings::RuntimeError>> {
        let query = match repository::Query::try_from(query) {
            Ok(query) => query,
            Err(error) => return Ok(Err(error)),
        };

        let (transaction, instance_id) = accessor.with(|mut access| {
            let state = access.get();

            (state.transaction.clone(), state.instance_id)
        });

        Ok(transaction
            .query_objects(instance_id, query)
            .await
            .map(|objects| objects.into_iter().map(Into::into).collect())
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

        let (transaction, parent) = accessor.with(|mut access| {
            let state = access.get();

            (state.transaction.clone(), state.instance_id)
        });

        Ok(transaction
            .create_instance(NewPluginInstance {
                plugin,
                parent: Some(parent),
                config,
            })
            .await
            .map(Into::into)
            .map_err(Into::into))
    }

    async fn get_instance(
        accessor: &Accessor<ExecutionState, Self>,
        id: String,
    ) -> wasmtime::Result<Result<Option<bindings::PluginInstance>, bindings::RuntimeError>> {
        let id = match id.parse::<PluginInstanceId>() {
            Ok(id) => id,
            Err(error) => return Ok(Err(error.into())),
        };

        let transaction = accessor.with(|mut access| access.get().transaction.clone());

        Ok(transaction
            .get_instance(id)
            .await
            .map(|instance| instance.map(Into::into))
            .map_err(Into::into))
    }

    async fn delete_instance(
        accessor: &Accessor<ExecutionState, Self>,
        id: String,
    ) -> wasmtime::Result<Result<Option<bindings::PluginInstance>, bindings::RuntimeError>> {
        let id = match id.parse::<PluginInstanceId>() {
            Ok(id) => id,
            Err(error) => return Ok(Err(error.into())),
        };

        let transaction = accessor.with(|mut access| access.get().transaction.clone());

        Ok(transaction
            .delete_instance(id)
            .await
            .map(|instance| instance.map(Into::into))
            .map_err(Into::into))
    }
}
