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
