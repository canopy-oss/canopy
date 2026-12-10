use canopy_plugin::canopy::server_plugin::storage::{
    self, CompositeKey, Direction, Key, Object, Put, Query,
};
use canopy_plugin::prelude::*;
use serde::{Deserialize, Serialize};

use crate::protocol::{Todo, TodoApi, TodoError};

struct TodoPlugin;

#[derive(Serialize, Deserialize)]
struct Value {
    id: String,
    title: String,
    completed: bool,
}

fn collection() -> Key {
    let key = Key::new("canopy");
    key.push("todo");

    key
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

    Ok(CompositeKey {
        collection_key: collection(),
        range_key: Some(Key::new(id)),
    })
}

fn task(object: Object) -> RpcResult<Todo, TodoError> {
    let value: Value = serde_json::from_str(&object.value)?;

    Ok(Todo {
        id: value.id,
        title: value.title,
        completed: value.completed,
        revision: object.revision,
        created_at: object.created_at,
        updated_at: object.updated_at,
    })
}

async fn put(value: Value) -> RpcResult<Todo, TodoError> {
    let object = Put {
        key: key(&value.id)?,
        value: serde_json::to_string(&value)?,
    };

    let object = storage::put_object(object).await?;

    task(object)
}

impl TodoApi for TodoPlugin {
    async fn create(ctx: &mut RpcContext, id: String, title: String) -> RpcResult<Todo, TodoError> {
        let title = title.trim();

        if title.is_empty() || title.chars().count() > 200 {
            return Err(TodoError::InvalidTitle.into());
        }

        if storage::get_object(key(&id)?).await?.is_some() {
            return Err(TodoError::AlreadyExists.into());
        }

        let todo = put(Value {
            id,
            title: title.into(),
            completed: false,
        })
        .await?;

        ctx.emit("todo.created", &todo)?;

        Ok(todo)
    }

    async fn get(_ctx: &mut RpcContext, id: String) -> RpcResult<Option<Todo>, TodoError> {
        let object = storage::get_object(key(&id)?).await?;

        object.map(task).transpose()
    }

    async fn list(
        _ctx: &mut RpcContext,
        limit: u64,
        descending: bool,
    ) -> RpcResult<Vec<Todo>, TodoError> {
        if limit == 0 || limit > 200 {
            return Err(TodoError::InvalidLimit.into());
        }

        let query = Query {
            collection_key: collection(),
            range: None,
            limit,
            direction: if descending {
                Direction::Desc
            } else {
                Direction::Asc
            },
        };

        let objects = storage::query_objects(query).await?;

        objects.into_iter().map(task).collect()
    }

    async fn complete(
        ctx: &mut RpcContext,
        id: String,
        completed: bool,
    ) -> RpcResult<Todo, TodoError> {
        let object = storage::get_object(key(&id)?)
            .await?
            .ok_or(TodoError::NotFound)?;

        let mut value: Value = serde_json::from_str(&object.value)?;
        value.completed = completed;

        let todo = put(value).await?;

        ctx.emit("todo.updated", &todo)?;

        Ok(todo)
    }

    async fn delete(ctx: &mut RpcContext, id: String) -> RpcResult<Option<Todo>, TodoError> {
        let object = storage::delete(key(&id)?).await?;
        let todo = object.map(task).transpose()?;

        if let Some(todo) = &todo {
            ctx.emit("todo.deleted", todo)?;
        }

        Ok(todo)
    }
}

canopy_plugin::export_service!(TodoPlugin, TodoApi);
