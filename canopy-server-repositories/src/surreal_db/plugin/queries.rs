//! Persistence queries shared by regular and transaction-backed plugin repositories.

use anyhow::anyhow;
use surrealdb::types::RecordId;

use super::{
    SurrealNewPluginInstance, SurrealObject, SurrealPluginInstance, SurrealPut, object_record_id,
};
use crate::{
    plugin::{
        CompositeKey, Direction, NewPluginInstance, Object, PluginInstance, PluginInstanceId,
        PluginRepositoryError, Put, Query,
    },
    surreal_db::SurrealQuery,
};

pub(super) async fn create_instance<Q: SurrealQuery>(
    query: &Q,
    instance: NewPluginInstance,
) -> Result<PluginInstance, PluginRepositoryError> {
    let content = SurrealNewPluginInstance {
        name: instance.plugin.name.to_string(),
        version: instance.plugin.version.to_string(),
        parent: instance.parent,
        config: instance.config,
    };

    let stored: Option<SurrealPluginInstance> =
        query.create("plugin_instance").content(content).await?;

    Ok(stored
        .ok_or_else(|| {
            PluginRepositoryError::EngineError(anyhow!(
                "expected inserted plugin instance, received None"
            ))
        })?
        .into())
}

pub(super) async fn get_instance<Q: SurrealQuery>(
    query: &Q,
    id: PluginInstanceId,
) -> Result<Option<PluginInstance>, PluginRepositoryError> {
    let stored: Option<SurrealPluginInstance> = query.select(RecordId::from(id)).await?;

    Ok(stored.map(Into::into))
}

pub(super) async fn delete_instance<Q: SurrealQuery>(
    query: &Q,
    id: PluginInstanceId,
) -> Result<Option<PluginInstance>, PluginRepositoryError> {
    let stored: Option<SurrealPluginInstance> = query.delete(RecordId::from(id)).await?;

    Ok(stored.map(Into::into))
}

pub(super) async fn put_object<Q: SurrealQuery>(
    query: &Q,
    instance_id: PluginInstanceId,
    object: Put,
) -> Result<Object, PluginRepositoryError> {
    let put = SurrealPut {
        plugin_instance: instance_id,
        collection_key: object.key.collection_key.clone(),
        range_key: object.key.range_key.clone(),
        value: object.value,
    };

    let Some(new_object): Option<SurrealObject> = query
        .upsert(object_record_id(instance_id, object.key))
        .merge(put)
        .await?
    else {
        return Err(PluginRepositoryError::EngineError(anyhow!(
            "expected inserted object, received None"
        )));
    };

    Ok(new_object.into())
}

pub(super) async fn get_object<Q: SurrealQuery>(
    query: &Q,
    instance_id: PluginInstanceId,
    key: CompositeKey,
) -> Result<Option<Object>, PluginRepositoryError> {
    let record: Option<SurrealObject> = query.select(object_record_id(instance_id, key)).await?;

    Ok(record.map(Into::into))
}

pub(super) async fn query_objects<Q: SurrealQuery>(
    query: &Q,
    instance_id: PluginInstanceId,
    request: Query,
) -> Result<Vec<Object>, PluginRepositoryError> {
    let statement = match request.direction {
        Direction::Asc => {
            "SELECT * FROM object WHERE plugin_instance = $plugin_instance AND collection_key = $collection AND ($start = NONE OR range_key >= $start) AND ($end = NONE OR range_key < $end) ORDER BY range_key ASC LIMIT $limit"
        }
        Direction::Desc => {
            "SELECT * FROM object WHERE plugin_instance = $plugin_instance AND collection_key = $collection AND ($start = NONE OR range_key >= $start) AND ($end = NONE OR range_key < $end) ORDER BY range_key DESC LIMIT $limit"
        }
    };

    let (start, end) = request
        .range
        .map(|range| (range.start, range.end))
        .unwrap_or_default();

    let mut response = query
        .query(statement)
        .bind(("plugin_instance", instance_id))
        .bind(("collection", request.collection_key.to_string()))
        .bind(("start", start.map(|key| key.to_string())))
        .bind(("end", end.map(|key| key.to_string())))
        .bind(("limit", request.limit))
        .await?
        .check()?;

    let records: Vec<SurrealObject> = response.take(0)?;

    Ok(records.into_iter().map(Into::into).collect())
}

pub(super) async fn delete_object<Q: SurrealQuery>(
    query: &Q,
    instance_id: PluginInstanceId,
    key: CompositeKey,
) -> Result<Option<Object>, PluginRepositoryError> {
    let deleted: Option<SurrealObject> = query.delete(object_record_id(instance_id, key)).await?;

    Ok(deleted.map(Into::into))
}
