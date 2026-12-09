use canopy_plugin::canopy::server_plugin::storage::{
    self, CompositeKey, Direction, Key, Object, Put, Query,
};
use canopy_plugin::{CanopyServerPlugin, InvokeResponse, PluginError, PluginEvent, RequestContext};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::protocol::{Complete, Create, Identify, List, Todo};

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

fn key(id: &str) -> Result<CompositeKey, PluginError> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err(PluginError::IncompatibleArgs("Invalid task ID".into()));
    }

    Ok(CompositeKey {
        collection_key: collection(),
        range_key: Some(Key::new(id)),
    })
}

fn decode<T: DeserializeOwned>(args: &str) -> Result<T, PluginError> {
    serde_json::from_str(args).map_err(|error| PluginError::IncompatibleArgs(error.to_string()))
}

fn encode<T: Serialize>(value: T) -> Result<String, PluginError> {
    serde_json::to_string(&value).map_err(|error| PluginError::RuntimeError(error.to_string()))
}

fn storage_error(error: storage::ObjectRepositoryError) -> PluginError {
    PluginError::RuntimeError(format!("Storage operation failed: {error:?}"))
}

fn task(object: Object) -> Result<Todo, PluginError> {
    let value: Value = serde_json::from_str(&object.value)
        .map_err(|error| PluginError::RuntimeError(error.to_string()))?;

    Ok(Todo {
        id: value.id,
        title: value.title,
        completed: value.completed,
        revision: object.revision,
        created_at: object.created_at,
        updated_at: object.updated_at,
    })
}

async fn put(value: Value) -> Result<Todo, PluginError> {
    let object = Put {
        key: key(&value.id)?,
        value: encode(&value)?,
    };

    let object = storage::put_object(object).await.map_err(storage_error)?;

    task(object)
}

fn response<T: Serialize>(value: T) -> Result<InvokeResponse, PluginError> {
    Ok(InvokeResponse {
        data: encode(value)?,
        events: Vec::new(),
    })
}

impl CanopyServerPlugin for TodoPlugin {
    async fn invoke(
        _: RequestContext,
        name: String,
        args: String,
    ) -> Result<InvokeResponse, PluginError> {
        match name.as_str() {
            "create" => {
                let request: Create = decode(&args)?;
                let title = request.title.trim();

                if title.is_empty() || title.chars().count() > 200 {
                    return Err(PluginError::IncompatibleArgs(
                        "Use a task title between 1 and 200 characters".into(),
                    ));
                }

                let existing = storage::get_object(key(&request.id)?)
                    .await
                    .map_err(storage_error)?;

                if existing.is_some() {
                    return Err(PluginError::IncompatibleArgs("Task already exists".into()));
                }

                let todo = put(Value {
                    id: request.id,
                    title: title.into(),
                    completed: false,
                })
                .await?;

                let data = encode(&todo)?;

                Ok(InvokeResponse {
                    events: vec![PluginEvent {
                        name: "todo.created".into(),
                        payload: data.clone(),
                    }],
                    data,
                })
            }
            "get" => {
                let request: Identify = decode(&args)?;

                let object = storage::get_object(key(&request.id)?)
                    .await
                    .map_err(storage_error)?;

                response(object.map(task).transpose()?)
            }
            "list" => {
                let request: List = decode(&args)?;

                if request.limit == 0 || request.limit > 200 {
                    return Err(PluginError::IncompatibleArgs(
                        "List limit must be between 1 and 200".into(),
                    ));
                }

                let query = Query {
                    collection_key: collection(),
                    range: None,
                    limit: request.limit,
                    direction: if request.descending {
                        Direction::Desc
                    } else {
                        Direction::Asc
                    },
                };

                let objects = storage::query_objects(query).await.map_err(storage_error)?;

                let todos = objects
                    .into_iter()
                    .map(task)
                    .collect::<Result<Vec<_>, _>>()?;

                response(todos)
            }
            "complete" => {
                let request: Complete = decode(&args)?;

                let object = storage::get_object(key(&request.id)?)
                    .await
                    .map_err(storage_error)?
                    .ok_or_else(|| PluginError::IncompatibleArgs("Task no longer exists".into()))?;

                let mut value: Value = serde_json::from_str(&object.value)
                    .map_err(|error| PluginError::RuntimeError(error.to_string()))?;

                value.completed = request.completed;

                let todo = put(value).await?;
                let data = encode(&todo)?;

                Ok(InvokeResponse {
                    events: vec![PluginEvent {
                        name: "todo.updated".into(),
                        payload: data.clone(),
                    }],
                    data,
                })
            }
            "delete" => {
                let request: Identify = decode(&args)?;

                let object = storage::delete(key(&request.id)?)
                    .await
                    .map_err(storage_error)?;

                let todo = object.map(task).transpose()?;

                match todo {
                    Some(todo) => {
                        let data = encode(&todo)?;

                        Ok(InvokeResponse {
                            events: vec![PluginEvent {
                                name: "todo.deleted".into(),
                                payload: data.clone(),
                            }],
                            data,
                        })
                    }
                    None => Ok(InvokeResponse {
                        data: "null".into(),
                        events: Vec::new(),
                    }),
                }
            }
            _ => Err(PluginError::InvalidName(name)),
        }
    }
}

canopy_plugin::canopy_server_plugin!(TodoPlugin);
