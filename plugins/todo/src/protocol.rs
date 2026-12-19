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

#[canopy_plugin::error]
pub enum TodoError {
    #[canopy_error(message = "Invalid task ID", code = InvalidArgument)]
    InvalidTaskId,
    #[canopy_error(
        message = "Use a task title between 1 and 200 characters",
        code = InvalidArgument
    )]
    InvalidTitle,
    #[canopy_error(message = "Task already exists", code = AlreadyExists)]
    AlreadyExists,
    #[canopy_error(message = "Task no longer exists", code = NotFound)]
    NotFound,
    #[canopy_error(message = "Invalid agent ID", code = InvalidArgument)]
    InvalidAgentId,
}

#[canopy_plugin::event(prefix = "todo")]
pub enum TodoEvent {
    Created(Todo),
    Updated(Todo),
    Deleted(Todo),
}

#[canopy_plugin::service(description = "Manages a list of todo tasks")]
pub trait TodoApi {
    #[canopy_function(description = "Create a new todo task")]
    async fn create(
        #[canopy_parameter(description = "Caller-chosen unique task ID")] id: String,
        #[canopy_parameter(description = "Task title between 1 and 200 characters")] title: String,
    ) -> Result<Todo, TodoError>;

    #[canopy_function(description = "Fetch a single todo task by ID")]
    async fn get(
        #[canopy_parameter(description = "ID of the task to fetch")] id: String,
    ) -> Result<Option<Todo>, TodoError>;

    #[canopy_function(
        description = "List todo tasks with cursor pagination, returning items and next cursor"
    )]
    async fn list(
        #[canopy_parameter(description = "Maximum number of tasks to return")]
        limit: std::num::NonZeroU16,
        #[canopy_parameter(description = "Sort newest-first when true")] descending: bool,
        #[canopy_parameter(
            description = "Omit to start from the first page; pass previous next cursor to paginate"
        )]
        after: Option<String>,
    ) -> Result<TodoPage, TodoError>;

    #[canopy_function(description = "Set whether a todo task is completed or incomplete")]
    async fn complete(
        #[canopy_parameter(description = "ID of the task to update")] id: String,
        #[canopy_parameter(description = "Desired completion state")] completed: bool,
    ) -> Result<Todo, TodoError>;

    #[canopy_function(description = "Permanently delete a todo task")]
    async fn delete(
        #[canopy_parameter(description = "ID of the task to delete")] id: String,
    ) -> Result<Option<Todo>, TodoError>;

    #[canopy_function(description = "Start an agent session for this todo list")]
    async fn trigger_agent(
        #[canopy_parameter(description = "ID of the agent user to start")] agent_id: String,
        #[canopy_parameter(description = "Initial prompt for the agent")] prompt: String,
    ) -> Result<String, TodoError>;
}
