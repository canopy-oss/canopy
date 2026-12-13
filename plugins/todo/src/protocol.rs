use canopy_plugin::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Todo {
    pub id: String,
    pub title: String,
    pub completed: bool,
    pub revision: u64,
    pub created_at: String,
    pub updated_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TodoPage {
    pub items: Vec<Todo>,
    pub next: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, CanopyPluginError)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TodoError {
    #[rpc_error("Invalid task ID", InvalidArgument)]
    InvalidTaskId,
    #[rpc_error("Use a task title between 1 and 200 characters", InvalidArgument)]
    InvalidTitle,
    #[rpc_error("Task already exists", AlreadyExists)]
    AlreadyExists,
    #[rpc_error("Task no longer exists", NotFound)]
    NotFound,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "name", content = "payload")]
pub enum TodoEvent {
    #[serde(rename = "todo.created")]
    Created(Todo),
    #[serde(rename = "todo.updated")]
    Updated(Todo),
    #[serde(rename = "todo.deleted")]
    Deleted(Todo),
}

#[canopy_plugin::service]
pub trait TodoApi {
    async fn create(id: String, title: String) -> Result<Todo, TodoError>;
    async fn get(id: String) -> Result<Option<Todo>, TodoError>;
    async fn list(
        limit: std::num::NonZeroU16,
        descending: bool,
        after: Option<String>,
    ) -> Result<TodoPage, TodoError>;
    async fn complete(id: String, completed: bool) -> Result<Todo, TodoError>;
    async fn delete(id: String) -> Result<Option<Todo>, TodoError>;
}
