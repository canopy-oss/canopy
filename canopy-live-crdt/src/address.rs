//! Container addressing types for LiveObject CRDT documents.

use serde::{Deserialize, Serialize};

/// Supported CRDT container kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ContainerKind {
    Map,
    List,
    MovableList,
    Tree,
    Text,
    Counter,
}

/// One navigation step from a root container to a nested child container.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PathSegment {
    Map {
        key: String,
    },
    List {
        index: usize,
    },
    TreeMeta {
        #[serde(rename = "nodeId")]
        node_id: String,
    },
}

/// Full address of a root or nested container within a [`crate::LiveDoc`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ContainerAddress {
    pub root: String,
    pub root_kind: ContainerKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts", ts(as = "Option<Vec<PathSegment>>", optional))]
    pub path: Vec<PathSegment>,
}

impl ContainerAddress {
    /// Creates an address targeting a root container directly.
    pub fn root(name: impl Into<String>, kind: ContainerKind) -> Self {
        Self {
            root: name.into(),
            root_kind: kind,
            path: Vec::new(),
        }
    }

    /// Appends a map key step to this address.
    pub fn map_key(mut self, key: impl Into<String>) -> Self {
        self.path.push(PathSegment::Map { key: key.into() });

        self
    }

    /// Appends a list index step to this address.
    pub fn list_index(mut self, index: usize) -> Self {
        self.path.push(PathSegment::List { index });

        self
    }

    /// Appends a tree node metadata map step to this address.
    pub fn tree_meta(mut self, node_id: impl Into<String>) -> Self {
        self.path.push(PathSegment::TreeMeta {
            node_id: node_id.into(),
        });

        self
    }
}
