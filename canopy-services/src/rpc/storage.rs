use canopy_server_repositories::object_store as repository;
use wasmtime::component::{Accessor, HasSelf, Resource};

use super::{ExecutionState, Key, canopy::server_plugin::storage as bindings};

impl ExecutionState {
    fn take_collection_key(&mut self, key: Resource<Key>) -> wasmtime::Result<Key> {
        let key = self.table.delete(key)?;

        Ok(key.prepend(self.instance_id.clone()))
    }

    fn take_key(
        &mut self,
        key: bindings::CompositeKey,
    ) -> wasmtime::Result<repository::CompositeKey> {
        let collection_key = self.take_collection_key(key.collection_key)?;

        let range_key = key
            .range_key
            .map(|key| self.table.delete(key))
            .transpose()?;

        Ok(repository::CompositeKey {
            collection_key,
            range_key,
        })
    }

    fn export_object(&mut self, object: repository::Object) -> wasmtime::Result<bindings::Object> {
        let collection_key = object
            .key
            .collection_key
            .strip_prefix(&self.instance_id)
            .ok_or_else(|| {
                wasmtime::Error::msg("storage returned a collection outside this instance")
            })?;

        let collection_key = self.table.push(collection_key)?;

        let range_key = object
            .key
            .range_key
            .map(|key| self.table.push(key))
            .transpose()?;

        Ok(bindings::Object {
            key: bindings::CompositeKey {
                collection_key,
                range_key,
            },
            revision: object.revision,
            created_at: object.created_at.to_rfc3339(),
            updated_at: object.updated_at.map(|time| time.to_rfc3339()),
            value: object.value.to_string(),
        })
    }
}

fn engine_error(error: impl std::fmt::Display) -> bindings::ObjectRepositoryError {
    bindings::ObjectRepositoryError::Engine(error.to_string())
}

impl bindings::HostKey for ExecutionState {
    fn new(&mut self, init: String) -> wasmtime::Result<Resource<Key>> {
        Ok(self.table.push(Key::new(init))?)
    }

    fn push(&mut self, key: Resource<Key>, value: String) -> wasmtime::Result<()> {
        let entry = self.table.get_mut(&key)?;
        *entry = entry.clone().push(value);

        Ok(())
    }

    fn drop(&mut self, key: Resource<Key>) -> wasmtime::Result<()> {
        self.table.delete(key)?;

        Ok(())
    }
}

impl bindings::Host for ExecutionState {}

impl bindings::HostWithStore<ExecutionState> for HasSelf<ExecutionState> {
    async fn put_object(
        accessor: &Accessor<ExecutionState, Self>,
        object: bindings::Put,
    ) -> wasmtime::Result<Result<bindings::Object, bindings::ObjectRepositoryError>> {
        let (objects, tenant_id, key) = accessor.with(|mut access| {
            let state = access.get();
            let key = state.take_key(object.key)?;

            Ok::<_, wasmtime::Error>((state.objects.clone(), state.tenant_id.clone(), key))
        })?;

        let value = match serde_json::from_str(&object.value) {
            Ok(value) => value,
            Err(error) => return Ok(Err(engine_error(error))),
        };

        let result = objects
            .put(&tenant_id, repository::Put { key, value })
            .await;

        match result {
            Ok(object) => Ok(Ok(
                accessor.with(|mut access| access.get().export_object(object))?
            )),
            Err(error) => Ok(Err(engine_error(error))),
        }
    }

    async fn get_object(
        accessor: &Accessor<ExecutionState, Self>,
        key: bindings::CompositeKey,
    ) -> wasmtime::Result<Result<Option<bindings::Object>, bindings::ObjectRepositoryError>> {
        let (objects, tenant_id, key) = accessor.with(|mut access| {
            let state = access.get();
            let key = state.take_key(key)?;

            Ok::<_, wasmtime::Error>((state.objects.clone(), state.tenant_id.clone(), key))
        })?;

        let result = objects.get(&tenant_id, key).await;

        match result {
            Ok(object) => Ok(Ok(object
                .map(|object| accessor.with(|mut access| access.get().export_object(object)))
                .transpose()?)),
            Err(error) => Ok(Err(engine_error(error))),
        }
    }

    async fn query_objects(
        accessor: &Accessor<ExecutionState, Self>,
        query: bindings::Query,
    ) -> wasmtime::Result<Result<Vec<bindings::Object>, bindings::ObjectRepositoryError>> {
        let (objects, tenant_id, query) = accessor.with(|mut access| {
            let state = access.get();
            let collection_key = state.take_collection_key(query.collection_key)?;

            let range = query
                .range
                .map(|range| -> wasmtime::Result<_> {
                    Ok(repository::RangeFilter {
                        start: range.start.map(|key| state.table.delete(key)).transpose()?,
                        end: range.end.map(|key| state.table.delete(key)).transpose()?,
                    })
                })
                .transpose()?;

            let query = repository::Query {
                collection_key,
                range,
                limit: usize::try_from(query.limit)?,
                direction: match query.direction {
                    bindings::Direction::Asc => repository::Direction::Asc,
                    bindings::Direction::Desc => repository::Direction::Desc,
                },
            };

            Ok::<_, wasmtime::Error>((state.objects.clone(), state.tenant_id.clone(), query))
        })?;

        let result = objects.query(&tenant_id, query).await;

        match result {
            Ok(objects) => Ok(Ok(objects
                .into_iter()
                .map(|object| accessor.with(|mut access| access.get().export_object(object)))
                .collect::<wasmtime::Result<_>>()?)),
            Err(error) => Ok(Err(engine_error(error))),
        }
    }

    async fn delete(
        accessor: &Accessor<ExecutionState, Self>,
        key: bindings::CompositeKey,
    ) -> wasmtime::Result<Result<Option<bindings::Object>, bindings::ObjectRepositoryError>> {
        let (objects, tenant_id, key) = accessor.with(|mut access| {
            let state = access.get();
            let key = state.take_key(key)?;

            Ok::<_, wasmtime::Error>((state.objects.clone(), state.tenant_id.clone(), key))
        })?;

        let result = objects.delete(&tenant_id, key).await;

        match result {
            Ok(object) => Ok(Ok(object
                .map(|object| accessor.with(|mut access| access.get().export_object(object)))
                .transpose()?)),
            Err(error) => Ok(Err(engine_error(error))),
        }
    }
}
