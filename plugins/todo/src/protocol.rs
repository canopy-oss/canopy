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

#[derive(Serialize, Deserialize)]
pub struct Create {
    pub id: String,
    pub title: String,
}

#[derive(Serialize, Deserialize)]
pub struct Identify {
    pub id: String,
}

#[derive(Serialize, Deserialize)]
pub struct Complete {
    pub id: String,
    pub completed: bool,
}

#[derive(Serialize, Deserialize)]
pub struct List {
    pub limit: u64,
    pub descending: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TodoError {
    #[error("Invalid task ID")]
    InvalidTaskId,
    #[error("Invalid request arguments: {message}")]
    InvalidArguments { message: String },
    #[error("Use a task title between 1 and 200 characters")]
    InvalidTitle,
    #[error("List limit must be between 1 and 200")]
    InvalidLimit,
    #[error("Task already exists")]
    AlreadyExists,
    #[error("Task no longer exists")]
    NotFound,
    #[error("Unknown function: {name}")]
    UnknownFunction { name: String },
}
