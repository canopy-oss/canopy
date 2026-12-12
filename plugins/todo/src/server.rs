use canopy_plugin::prelude::*;
use canopy_plugin::runtime::{
    CollectionKey, CompositeKey, Direction, ObjectQuery, RangeKey, StoredObject,
};
use serde::{Deserialize, Serialize};

use crate::protocol::{Todo, TodoApi, TodoError, TodoEvent};

struct TodoPlugin;

#[derive(Serialize, Deserialize)]
struct Value {
    id: String,
    title: String,
    completed: bool,
}

fn collection() -> CollectionKey {
    CollectionKey::new("tasks").expect("static collection key")
}

fn key(id: &str) -> RpcResult<CompositeKey, TodoError> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err(TodoError::InvalidTaskId.into());
    }

    Ok(CompositeKey::new(collection(), Some(RangeKey::new(id)?)))
}

impl From<StoredObject<Value>> for Todo {
    fn from(object: StoredObject<Value>) -> Self {
        Self {
            id: object.value.id,
            title: object.value.title,
            completed: object.value.completed,
            revision: object.revision,
            created_at: object.created_at.to_rfc3339(),
            updated_at: object.updated_at.map(|time| time.to_rfc3339()),
        }
    }
}

async fn put(runtime: &PluginRuntimeService, value: Value) -> RpcResult<Todo, TodoError> {
    let object = runtime.put_object(key(&value.id)?, &value).await?;

    Ok(object.into())
}

impl TodoApi for TodoPlugin {
    async fn create(ctx: &mut RpcContext, id: String, title: String) -> RpcResult<Todo, TodoError> {
        let title = title.trim();

        if title.is_empty() || title.chars().count() > 200 {
            return Err(TodoError::InvalidTitle.into());
        }

        let runtime = ctx.runtime();

        if runtime.get_object::<Value>(key(&id)?).await?.is_some() {
            return Err(TodoError::AlreadyExists.into());
        }

        let todo = put(
            runtime,
            Value {
                id,
                title: title.into(),
                completed: false,
            },
        )
        .await?;

        ctx.emit_event(&TodoEvent::Created(todo.clone()))?;

        Ok(todo)
    }

    async fn get(ctx: &mut RpcContext, id: String) -> RpcResult<Option<Todo>, TodoError> {
        let object = ctx.runtime().get_object::<Value>(key(&id)?).await?;

        Ok(object.map(Into::into))
    }

    async fn list(
        ctx: &mut RpcContext,
        limit: u64,
        descending: bool,
    ) -> RpcResult<Vec<Todo>, TodoError> {
        if limit == 0 || limit > 200 {
            return Err(TodoError::InvalidLimit.into());
        }

        let objects = ctx
            .runtime()
            .query_objects::<Value>(ObjectQuery {
                collection_key: collection(),
                range: None,
                limit,
                direction: if descending {
                    Direction::Desc
                } else {
                    Direction::Asc
                },
            })
            .await?;

        Ok(objects.into_iter().map(Into::into).collect())
    }

    async fn complete(
        ctx: &mut RpcContext,
        id: String,
        completed: bool,
    ) -> RpcResult<Todo, TodoError> {
        let runtime = ctx.runtime();

        let mut value = runtime
            .get_object::<Value>(key(&id)?)
            .await?
            .ok_or(TodoError::NotFound)?
            .value;

        value.completed = completed;

        let todo = put(runtime, value).await?;

        ctx.emit_event(&TodoEvent::Updated(todo.clone()))?;

        Ok(todo)
    }

    async fn delete(ctx: &mut RpcContext, id: String) -> RpcResult<Option<Todo>, TodoError> {
        let todo: Option<Todo> = ctx
            .runtime()
            .delete_object::<Value>(key(&id)?)
            .await?
            .map(Into::into);

        if let Some(todo) = &todo {
            ctx.emit_event(&TodoEvent::Deleted(todo.clone()))?;
        }

        Ok(todo)
    }
}

canopy_plugin::export_service!(TodoPlugin, TodoApi);
