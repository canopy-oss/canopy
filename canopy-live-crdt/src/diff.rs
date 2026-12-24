//! Materialized document snapshots and fine-grained structural diffs for LiveObjects.

use std::collections::BTreeMap;

use loro::{
    Container, ContainerID, ContainerType, Index, LoroDoc, TextDelta, TreeExternalDiff,
    TreeParentId, ValueOrContainer,
    event::{ContainerDiff, Diff, DiffEvent, ListDiffItem},
};
use serde::{Deserialize, Serialize};

use crate::{
    address::{ContainerAddress, ContainerKind, PathSegment},
    value::LiveValue,
};

/// Origin category for a [`LiveDiffBatch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum LiveDiffOrigin {
    Local,
    Remote,
    Undo,
    Redo,
    Reconcile,
}

/// One text delta run in a [`LiveDiffKind::Text`] event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum LiveTextDelta {
    Retain {
        retain: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional, type = "Record<string, unknown> | null"))]
        attributes: Option<BTreeMap<String, LiveValue>>,
    },
    Insert {
        insert: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional, type = "Record<string, unknown> | null"))]
        attributes: Option<BTreeMap<String, LiveValue>>,
    },
    Delete {
        delete: usize,
    },
}

/// One list delta item in a [`LiveDiffKind::List`] event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum LiveListDiffItem {
    Retain {
        retain: usize,
    },
    Delete {
        delete: usize,
    },
    Insert {
        #[cfg_attr(feature = "ts", ts(type = "unknown[]"))]
        insert: Vec<LiveValue>,
        #[serde(rename = "isMove")]
        is_move: bool,
    },
}

/// One tree mutation item in a [`LiveDiffKind::Tree`] event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum LiveTreeDiffItem {
    Create {
        #[serde(rename = "nodeId")]
        node_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        parent: Option<String>,
        index: usize,
        #[serde(rename = "fractionalIndex")]
        fractional_index: String,
        #[cfg_attr(feature = "ts", ts(type = "unknown"))]
        meta: LiveValue,
    },
    Move {
        #[serde(rename = "nodeId")]
        node_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        parent: Option<String>,
        index: usize,
        #[serde(rename = "fractionalIndex")]
        fractional_index: String,
        #[serde(default, rename = "oldParent", skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        old_parent: Option<String>,
        #[serde(rename = "oldIndex")]
        old_index: usize,
    },
    Delete {
        #[serde(rename = "nodeId")]
        node_id: String,
        #[serde(default, rename = "oldParent", skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        old_parent: Option<String>,
        #[serde(rename = "oldIndex")]
        old_index: usize,
    },
}

/// Fine-grained container diff payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LiveDiffKind {
    Map {
        #[cfg_attr(feature = "ts", ts(type = "Record<string, unknown>"))]
        updated: BTreeMap<String, LiveValue>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(feature = "ts", ts(as = "Option<Vec<String>>", optional))]
        deleted: Vec<String>,
    },
    List {
        delta: Vec<LiveListDiffItem>,
    },
    Text {
        delta: Vec<LiveTextDelta>,
    },
    Tree {
        items: Vec<LiveTreeDiffItem>,
    },
    Counter {
        delta: f64,
    },
}

/// One container-scoped diff emitted after a local or remote document change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LiveContainerDiff {
    pub target: ContainerAddress,
    pub diff: LiveDiffKind,
}

/// Batch of container diffs emitted by a single commit, import, undo, or redo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LiveDiffBatch {
    pub origin: LiveDiffOrigin,
    pub diffs: Vec<LiveContainerDiff>,
}

impl TryFrom<ContainerType> for ContainerKind {
    type Error = ();

    fn try_from(kind: ContainerType) -> Result<Self, Self::Error> {
        match kind {
            ContainerType::Map => Ok(Self::Map),
            ContainerType::List => Ok(Self::List),
            ContainerType::MovableList => Ok(Self::MovableList),
            ContainerType::Tree => Ok(Self::Tree),
            ContainerType::Text => Ok(Self::Text),
            ContainerType::Counter => Ok(Self::Counter),
            ContainerType::Unknown(_) => Err(()),
        }
    }
}

impl From<&TextDelta> for LiveTextDelta {
    fn from(delta: &TextDelta) -> Self {
        match delta {
            TextDelta::Retain { retain, attributes } => Self::Retain {
                retain: *retain,
                attributes: attributes.as_ref().map(|attrs| {
                    attrs
                        .iter()
                        .map(|(key, val)| (key.clone(), LiveValue::from(val)))
                        .collect()
                }),
            },
            TextDelta::Insert { insert, attributes } => Self::Insert {
                insert: insert.clone(),
                attributes: attributes.as_ref().map(|attrs| {
                    attrs
                        .iter()
                        .map(|(key, val)| (key.clone(), LiveValue::from(val)))
                        .collect()
                }),
            },
            TextDelta::Delete { delete } => Self::Delete { delete: *delete },
        }
    }
}

impl From<&ListDiffItem> for LiveListDiffItem {
    fn from(item: &ListDiffItem) -> Self {
        match item {
            ListDiffItem::Retain { retain } => Self::Retain { retain: *retain },
            ListDiffItem::Delete { delete } => Self::Delete { delete: *delete },
            ListDiffItem::Insert { insert, is_move } => Self::Insert {
                insert: insert.iter().map(LiveValue::from).collect(),
                is_move: *is_move,
            },
        }
    }
}

fn tree_parent_to_option(parent: TreeParentId) -> Option<String> {
    match parent {
        TreeParentId::Root | TreeParentId::Deleted | TreeParentId::Unexist => None,
        TreeParentId::Node(id) => Some(id.to_string()),
    }
}

impl From<&ValueOrContainer> for LiveValue {
    fn from(value: &ValueOrContainer) -> Self {
        match value {
            ValueOrContainer::Value(val) => Self::from(val),
            ValueOrContainer::Container(container) => Self::from(container),
        }
    }
}

impl From<&Container> for LiveValue {
    fn from(container: &Container) -> Self {
        match container {
            Container::Map(map) => Self::from(&map.get_deep_value()),
            Container::List(list) => Self::from(&list.get_deep_value()),
            Container::MovableList(list) => Self::from(&list.get_deep_value()),
            Container::Tree(tree) => Self::from(&tree.get_value_with_meta()),
            Container::Text(text) => Self::String(text.to_string()),
            Container::Counter(counter) => Self::Float(counter.get_value()),
            Container::Unknown(_) => Self::Null,
        }
    }
}

fn address_from_path(
    target: &ContainerID,
    path: &[(ContainerID, Index)],
) -> Option<ContainerAddress> {
    if let ContainerID::Root {
        name,
        container_type,
    } = target
    {
        return Some(ContainerAddress::root(
            name.as_str(),
            ContainerKind::try_from(*container_type).ok()?,
        ));
    }

    let (first_id, _) = path.first()?;

    let ContainerID::Root {
        name,
        container_type,
    } = first_id
    else {
        return None;
    };

    let mut segments = Vec::with_capacity(path.len());

    for (_, index) in path {
        match index {
            Index::Key(key) => segments.push(PathSegment::Map {
                key: key.as_str().to_owned(),
            }),
            Index::Seq(seq) => segments.push(PathSegment::List { index: *seq }),
            Index::Node(node_id) => segments.push(PathSegment::TreeMeta {
                node_id: node_id.to_string(),
            }),
        }
    }

    Some(ContainerAddress {
        root: name.as_str().to_owned(),
        root_kind: ContainerKind::try_from(*container_type).ok()?,
        path: segments,
    })
}

fn convert_container_diff(doc: &LoroDoc, event: &ContainerDiff<'_>) -> Option<LiveContainerDiff> {
    let target = address_from_path(event.target, event.path)?;

    let diff = match &event.diff {
        Diff::Map(map_delta) => {
            let mut updated = BTreeMap::new();
            let mut deleted = Vec::new();

            for (key, maybe_val) in &map_delta.updated {
                match maybe_val {
                    Some(val) => {
                        updated.insert(key.as_ref().to_owned(), LiveValue::from(val));
                    }
                    None => deleted.push(key.as_ref().to_owned()),
                }
            }

            LiveDiffKind::Map { updated, deleted }
        }

        Diff::List(items) => LiveDiffKind::List {
            delta: items.iter().map(Into::into).collect(),
        },

        Diff::Text(deltas) => LiveDiffKind::Text {
            delta: deltas.iter().map(Into::into).collect(),
        },

        Diff::Tree(tree_diff) => {
            let tree = match doc.get_container(event.target.clone()) {
                Some(Container::Tree(tree)) => Some(tree),
                _ => None,
            };

            let mut items = Vec::with_capacity(tree_diff.diff.len());

            for item in &tree_diff.diff {
                let node_id = item.target.to_string();

                match &item.action {
                    TreeExternalDiff::Create {
                        parent,
                        index,
                        position,
                    } => {
                        let meta = tree
                            .as_ref()
                            .and_then(|tree| tree.get_meta(item.target).ok())
                            .map(|meta| LiveValue::from(&meta.get_deep_value()))
                            .unwrap_or_else(|| LiveValue::Map(BTreeMap::new()));

                        items.push(LiveTreeDiffItem::Create {
                            node_id,
                            parent: tree_parent_to_option(*parent),
                            index: *index,
                            fractional_index: position.to_string(),
                            meta,
                        });
                    }
                    TreeExternalDiff::Move {
                        parent,
                        index,
                        position,
                        old_parent,
                        old_index,
                    } => {
                        items.push(LiveTreeDiffItem::Move {
                            node_id,
                            parent: tree_parent_to_option(*parent),
                            index: *index,
                            fractional_index: position.to_string(),
                            old_parent: tree_parent_to_option(*old_parent),
                            old_index: *old_index,
                        });
                    }
                    TreeExternalDiff::Delete {
                        old_parent,
                        old_index,
                    } => {
                        items.push(LiveTreeDiffItem::Delete {
                            node_id,
                            old_parent: tree_parent_to_option(*old_parent),
                            old_index: *old_index,
                        });
                    }
                }
            }

            LiveDiffKind::Tree { items }
        }

        Diff::Counter(delta) => LiveDiffKind::Counter { delta: *delta },

        Diff::Unknown => return None,
    };

    Some(LiveContainerDiff { target, diff })
}

/// Converts a [`DiffEvent`] into a [`LiveDiffBatch`] using `doc` to read tree metadata.
pub(crate) fn convert_diff_event(doc: &LoroDoc, event: &DiffEvent<'_>) -> LiveDiffBatch {
    let origin = match event.origin {
        "remote" => LiveDiffOrigin::Remote,
        "undo" => LiveDiffOrigin::Undo,
        "redo" => LiveDiffOrigin::Redo,
        "reconcile" => LiveDiffOrigin::Reconcile,
        _ => match event.triggered_by {
            loro::EventTriggerKind::Import => LiveDiffOrigin::Remote,
            loro::EventTriggerKind::Local => LiveDiffOrigin::Local,
            loro::EventTriggerKind::Checkout => LiveDiffOrigin::Reconcile,
        },
    };

    let diffs = event
        .events
        .iter()
        .filter_map(|diff| convert_container_diff(doc, diff))
        .collect();

    LiveDiffBatch { origin, diffs }
}
