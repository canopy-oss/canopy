//! Structured CRDT mutation operations applied to a [`crate::LiveDoc`].

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use loro::{
    Container, LoroCounter, LoroDoc, LoroList, LoroMap, LoroMovableList, LoroText, LoroTree,
    LoroValue, TreeID, TreeParentId, UpdateOptions, ValueOrContainer,
};
use serde::{Deserialize, Serialize};

use crate::{
    LiveCrdtError,
    address::{ContainerAddress, ContainerKind, PathSegment},
    value::LiveValue,
};

/// Maximum number of optimistic client tree node aliases retained per replica.
const MAX_TEMP_TREE_ALIASES: usize = 4096;

/// A single structured mutation operation against a LiveObject CRDT container.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum LiveOp {
    MapSet {
        target: ContainerAddress,
        key: String,
        #[cfg_attr(feature = "ts", ts(type = "unknown"))]
        value: LiveValue,
    },
    MapSetContainer {
        target: ContainerAddress,
        key: String,
        kind: ContainerKind,
    },
    MapDelete {
        target: ContainerAddress,
        key: String,
    },
    ListInsert {
        target: ContainerAddress,
        index: usize,
        #[cfg_attr(feature = "ts", ts(type = "unknown"))]
        value: LiveValue,
    },
    ListInsertContainer {
        target: ContainerAddress,
        index: usize,
        kind: ContainerKind,
    },
    ListDelete {
        target: ContainerAddress,
        index: usize,
        len: usize,
    },
    MovableListInsert {
        target: ContainerAddress,
        index: usize,
        #[cfg_attr(feature = "ts", ts(type = "unknown"))]
        value: LiveValue,
    },
    MovableListInsertContainer {
        target: ContainerAddress,
        index: usize,
        kind: ContainerKind,
    },
    MovableListSet {
        target: ContainerAddress,
        index: usize,
        #[cfg_attr(feature = "ts", ts(type = "unknown"))]
        value: LiveValue,
    },
    MovableListMove {
        target: ContainerAddress,
        from: usize,
        to: usize,
    },
    MovableListDelete {
        target: ContainerAddress,
        index: usize,
        len: usize,
    },
    TreeCreate {
        target: ContainerAddress,
        #[serde(default, rename = "clientRef", skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        client_ref: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        parent: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        index: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional, type = "Record<string, unknown> | null"))]
        meta: Option<BTreeMap<String, LiveValue>>,
    },
    TreeMove {
        target: ContainerAddress,
        #[serde(rename = "nodeId")]
        node_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        parent: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        index: Option<usize>,
    },
    TreeDelete {
        target: ContainerAddress,
        #[serde(rename = "nodeId")]
        node_id: String,
    },
    TextInsert {
        target: ContainerAddress,
        index: usize,
        text: String,
    },
    TextDelete {
        target: ContainerAddress,
        index: usize,
        len: usize,
    },
    TextUpdate {
        target: ContainerAddress,
        text: String,
    },
    TextMark {
        target: ContainerAddress,
        start: usize,
        end: usize,
        key: String,
        #[cfg_attr(feature = "ts", ts(type = "unknown"))]
        value: LiveValue,
    },
    TextUnmark {
        target: ContainerAddress,
        start: usize,
        end: usize,
        key: String,
    },
    CounterInc {
        target: ContainerAddress,
        delta: f64,
    },
}

/// Resolution table mapping temporary client tree references to tree node identifiers.
#[derive(Debug, Default, Clone)]
pub struct TempTreeIdMap {
    aliases: HashMap<String, String>,
    order: VecDeque<String>,
}

impl TempTreeIdMap {
    /// Registers a mapping from `client_ref` to a resolved `tree_id`.
    pub fn insert(&mut self, client_ref: String, tree_id: String) {
        if !self.aliases.contains_key(&client_ref) {
            self.order.push_back(client_ref.clone());
        }

        self.aliases.insert(client_ref, tree_id);

        while self.aliases.len() > MAX_TEMP_TREE_ALIASES {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };

            self.aliases.remove(&oldest);
        }
    }

    /// Resolves a node identifier that may be either a temporary client ref or a tree node ID.
    pub fn resolve<'a>(&'a self, id: &'a str) -> &'a str {
        self.aliases.get(id).map(String::as_str).unwrap_or(id)
    }

    /// Returns all registered temporary-to-resolved tree node mappings.
    pub fn entries(&self) -> &HashMap<String, String> {
        &self.aliases
    }
}

/// Newly resolved optimistic tree node identifiers returned by [`apply_ops`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedOpsMeta {
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub created_tree_nodes: HashMap<String, String>,
}

pub(crate) fn parse_tree_id(raw: &str, aliases: &TempTreeIdMap) -> Result<TreeID, LiveCrdtError> {
    let resolved = aliases.resolve(raw);

    TreeID::try_from(resolved).map_err(|_| {
        LiveCrdtError::InvalidOperation(anyhow::anyhow!("invalid tree node id '{raw}'"))
    })
}

fn parse_tree_parent(
    parent: Option<&str>,
    aliases: &TempTreeIdMap,
) -> Result<TreeParentId, LiveCrdtError> {
    match parent {
        None => Ok(TreeParentId::Root),
        Some(raw) => Ok(TreeParentId::Node(parse_tree_id(raw, aliases)?)),
    }
}

fn validate_tree_ref(
    raw: &str,
    aliases: &TempTreeIdMap,
    pending_refs: &HashSet<String>,
) -> Result<(), LiveCrdtError> {
    if pending_refs.contains(raw) {
        return Ok(());
    }

    let _ = parse_tree_id(raw, aliases)?;

    Ok(())
}

/// Validates static container kinds, path shapes, and tree node identifiers before mutating `doc`.
pub(crate) fn validate_ops(
    _doc: &LoroDoc,
    ops: &[LiveOp],
    aliases: &TempTreeIdMap,
) -> Result<(), LiveCrdtError> {
    let mut pending_refs = HashSet::new();

    for op in ops {
        let (target, expected_kind) = match op {
            LiveOp::MapSet { target, .. }
            | LiveOp::MapSetContainer { target, .. }
            | LiveOp::MapDelete { target, .. } => (target, ContainerKind::Map),
            LiveOp::ListInsert { target, .. }
            | LiveOp::ListInsertContainer { target, .. }
            | LiveOp::ListDelete { target, .. } => (target, ContainerKind::List),
            LiveOp::MovableListInsert { target, .. }
            | LiveOp::MovableListInsertContainer { target, .. }
            | LiveOp::MovableListSet { target, .. }
            | LiveOp::MovableListMove { target, .. }
            | LiveOp::MovableListDelete { target, .. } => (target, ContainerKind::MovableList),
            LiveOp::TreeCreate { target, .. }
            | LiveOp::TreeMove { target, .. }
            | LiveOp::TreeDelete { target, .. } => (target, ContainerKind::Tree),
            LiveOp::TextInsert { target, .. }
            | LiveOp::TextDelete { target, .. }
            | LiveOp::TextUpdate { target, .. }
            | LiveOp::TextMark { target, .. }
            | LiveOp::TextUnmark { target, .. } => (target, ContainerKind::Text),
            LiveOp::CounterInc { target, .. } => (target, ContainerKind::Counter),
        };

        if target.path.is_empty() && target.root_kind != expected_kind {
            return Err(LiveCrdtError::InvalidOperation(anyhow::anyhow!(
                "operation expected {expected_kind:?} container, got {:?}",
                target.root_kind,
            )));
        }

        for segment in &target.path {
            if let PathSegment::TreeMeta { node_id } = segment {
                validate_tree_ref(node_id, aliases, &pending_refs)?;
            }
        }

        match op {
            LiveOp::TreeCreate {
                client_ref, parent, ..
            } => {
                if let Some(parent) = parent {
                    validate_tree_ref(parent, aliases, &pending_refs)?;
                }

                if let Some(temp_ref) = client_ref {
                    pending_refs.insert(temp_ref.clone());
                }
            }
            LiveOp::TreeMove {
                node_id, parent, ..
            } => {
                validate_tree_ref(node_id, aliases, &pending_refs)?;

                if let Some(parent) = parent {
                    validate_tree_ref(parent, aliases, &pending_refs)?;
                }
            }
            LiveOp::TreeDelete { node_id, .. } => {
                validate_tree_ref(node_id, aliases, &pending_refs)?;
            }
            _ => {}
        }
    }

    Ok(())
}

fn resolve_container(
    doc: &LoroDoc,
    address: &ContainerAddress,
    aliases: &TempTreeIdMap,
    expected_leaf: Option<ContainerKind>,
) -> Result<Container, LiveCrdtError> {
    let mut current: Container = match address.root_kind {
        ContainerKind::Map => Container::Map(doc.get_map(address.root.as_str())),
        ContainerKind::List => Container::List(doc.get_list(address.root.as_str())),
        ContainerKind::MovableList => {
            Container::MovableList(doc.get_movable_list(address.root.as_str()))
        }
        ContainerKind::Tree => {
            let tree = doc.get_tree(address.root.as_str());
            tree.enable_fractional_index(0);

            Container::Tree(tree)
        }
        ContainerKind::Text => Container::Text(doc.get_text(address.root.as_str())),
        ContainerKind::Counter => Container::Counter(doc.get_counter(address.root.as_str())),
    };

    let last_index = address.path.len().saturating_sub(1);

    for (idx, segment) in address.path.iter().enumerate() {
        let is_last = idx == last_index;

        let next_kind = if is_last {
            expected_leaf.unwrap_or(ContainerKind::Map)
        } else {
            match &address.path[idx + 1] {
                PathSegment::Map { .. } => ContainerKind::Map,
                PathSegment::List { .. } => ContainerKind::List,
                PathSegment::TreeMeta { .. } => ContainerKind::Tree,
            }
        };

        current = match (current, segment) {
            (Container::Map(map), PathSegment::Map { key }) => {
                get_or_create_map_child(&map, key, next_kind)?
            }
            (Container::List(list), PathSegment::List { index }) => match list.get(*index) {
                Some(ValueOrContainer::Container(container)) => container,
                _ => {
                    return Err(LiveCrdtError::InvalidOperation(anyhow::anyhow!(
                        "missing container at list index {index}"
                    )));
                }
            },
            (Container::MovableList(list), PathSegment::List { index }) => match list.get(*index) {
                Some(ValueOrContainer::Container(container)) => container,
                _ => {
                    return Err(LiveCrdtError::InvalidOperation(anyhow::anyhow!(
                        "missing container at movable list index {index}"
                    )));
                }
            },
            (Container::Tree(tree), PathSegment::TreeMeta { node_id }) => {
                tree.enable_fractional_index(0);

                let id = parse_tree_id(node_id, aliases)?;
                let meta = tree.get_meta(id)?;

                Container::Map(meta)
            }
            (_, segment) => {
                return Err(LiveCrdtError::InvalidOperation(anyhow::anyhow!(
                    "container path segment {segment:?} does not match parent container type"
                )));
            }
        };
    }

    Ok(current)
}

fn get_or_create_map_child(
    map: &LoroMap,
    key: &str,
    kind: ContainerKind,
) -> Result<Container, LiveCrdtError> {
    if let Some(ValueOrContainer::Container(existing)) = map.get(key) {
        return Ok(existing);
    }

    let container = match kind {
        ContainerKind::Map => Container::Map(map.ensure_mergeable_map(key)?),
        ContainerKind::List => Container::List(map.ensure_mergeable_list(key)?),
        ContainerKind::MovableList => {
            Container::MovableList(map.ensure_mergeable_movable_list(key)?)
        }
        ContainerKind::Tree => {
            let tree = map.ensure_mergeable_tree(key)?;
            tree.enable_fractional_index(0);

            Container::Tree(tree)
        }
        ContainerKind::Text => Container::Text(map.ensure_mergeable_text(key)?),
        ContainerKind::Counter => Container::Counter(map.ensure_mergeable_counter(key)?),
    };

    Ok(container)
}

fn expect_map(container: Container) -> Result<LoroMap, LiveCrdtError> {
    match container {
        Container::Map(map) => Ok(map),
        _ => Err(LiveCrdtError::InvalidOperation(anyhow::anyhow!(
            "expected map container"
        ))),
    }
}

fn expect_list(container: Container) -> Result<LoroList, LiveCrdtError> {
    match container {
        Container::List(list) => Ok(list),
        _ => Err(LiveCrdtError::InvalidOperation(anyhow::anyhow!(
            "expected list container"
        ))),
    }
}

fn expect_movable_list(container: Container) -> Result<LoroMovableList, LiveCrdtError> {
    match container {
        Container::MovableList(list) => Ok(list),
        _ => Err(LiveCrdtError::InvalidOperation(anyhow::anyhow!(
            "expected movable_list container"
        ))),
    }
}

fn expect_tree(container: Container) -> Result<LoroTree, LiveCrdtError> {
    match container {
        Container::Tree(tree) => {
            tree.enable_fractional_index(0);

            Ok(tree)
        }
        _ => Err(LiveCrdtError::InvalidOperation(anyhow::anyhow!(
            "expected tree container"
        ))),
    }
}

fn expect_text(container: Container) -> Result<LoroText, LiveCrdtError> {
    match container {
        Container::Text(text) => Ok(text),
        _ => Err(LiveCrdtError::InvalidOperation(anyhow::anyhow!(
            "expected text container"
        ))),
    }
}

fn expect_counter(container: Container) -> Result<LoroCounter, LiveCrdtError> {
    match container {
        Container::Counter(counter) => Ok(counter),
        _ => Err(LiveCrdtError::InvalidOperation(anyhow::anyhow!(
            "expected counter container"
        ))),
    }
}

/// Applies a batch of [`LiveOp`] mutations to `doc`, updating `aliases` for any newly created tree nodes.
pub(crate) fn apply_ops(
    doc: &LoroDoc,
    ops: &[LiveOp],
    aliases: &mut TempTreeIdMap,
) -> Result<AppliedOpsMeta, LiveCrdtError> {
    let mut meta = AppliedOpsMeta::default();

    for op in ops {
        match op {
            LiveOp::MapSet { target, key, value } => {
                let map = expect_map(resolve_container(
                    doc,
                    target,
                    aliases,
                    Some(ContainerKind::Map),
                )?)?;

                map.insert(key, LoroValue::from(value))?;
            }

            LiveOp::MapSetContainer { target, key, kind } => {
                let map = expect_map(resolve_container(
                    doc,
                    target,
                    aliases,
                    Some(ContainerKind::Map),
                )?)?;

                match kind {
                    ContainerKind::Map => {
                        map.insert_container(key, LoroMap::new())?;
                    }
                    ContainerKind::List => {
                        map.insert_container(key, LoroList::new())?;
                    }
                    ContainerKind::MovableList => {
                        map.insert_container(key, LoroMovableList::new())?;
                    }
                    ContainerKind::Tree => {
                        let tree = map.insert_container(key, LoroTree::new())?;
                        tree.enable_fractional_index(0);
                    }
                    ContainerKind::Text => {
                        map.insert_container(key, LoroText::new())?;
                    }
                    ContainerKind::Counter => {
                        map.insert_container(key, LoroCounter::new())?;
                    }
                }
            }

            LiveOp::MapDelete { target, key } => {
                let map = expect_map(resolve_container(
                    doc,
                    target,
                    aliases,
                    Some(ContainerKind::Map),
                )?)?;

                map.delete(key)?;
            }

            LiveOp::ListInsert {
                target,
                index,
                value,
            } => {
                let list = expect_list(resolve_container(
                    doc,
                    target,
                    aliases,
                    Some(ContainerKind::List),
                )?)?;

                list.insert(*index, LoroValue::from(value))?;
            }

            LiveOp::ListInsertContainer {
                target,
                index,
                kind,
            } => {
                let list = expect_list(resolve_container(
                    doc,
                    target,
                    aliases,
                    Some(ContainerKind::List),
                )?)?;

                match kind {
                    ContainerKind::Map => {
                        list.insert_container(*index, LoroMap::new())?;
                    }
                    ContainerKind::List => {
                        list.insert_container(*index, LoroList::new())?;
                    }
                    ContainerKind::MovableList => {
                        list.insert_container(*index, LoroMovableList::new())?;
                    }
                    ContainerKind::Tree => {
                        let tree = list.insert_container(*index, LoroTree::new())?;
                        tree.enable_fractional_index(0);
                    }
                    ContainerKind::Text => {
                        list.insert_container(*index, LoroText::new())?;
                    }
                    ContainerKind::Counter => {
                        list.insert_container(*index, LoroCounter::new())?;
                    }
                }
            }

            LiveOp::ListDelete { target, index, len } => {
                let list = expect_list(resolve_container(
                    doc,
                    target,
                    aliases,
                    Some(ContainerKind::List),
                )?)?;

                list.delete(*index, *len)?;
            }

            LiveOp::MovableListInsert {
                target,
                index,
                value,
            } => {
                let list = expect_movable_list(resolve_container(
                    doc,
                    target,
                    aliases,
                    Some(ContainerKind::MovableList),
                )?)?;

                list.insert(*index, LoroValue::from(value))?;
            }

            LiveOp::MovableListInsertContainer {
                target,
                index,
                kind,
            } => {
                let list = expect_movable_list(resolve_container(
                    doc,
                    target,
                    aliases,
                    Some(ContainerKind::MovableList),
                )?)?;

                match kind {
                    ContainerKind::Map => {
                        list.insert_container(*index, LoroMap::new())?;
                    }
                    ContainerKind::List => {
                        list.insert_container(*index, LoroList::new())?;
                    }
                    ContainerKind::MovableList => {
                        list.insert_container(*index, LoroMovableList::new())?;
                    }
                    ContainerKind::Tree => {
                        let tree = list.insert_container(*index, LoroTree::new())?;
                        tree.enable_fractional_index(0);
                    }
                    ContainerKind::Text => {
                        list.insert_container(*index, LoroText::new())?;
                    }
                    ContainerKind::Counter => {
                        list.insert_container(*index, LoroCounter::new())?;
                    }
                }
            }

            LiveOp::MovableListSet {
                target,
                index,
                value,
            } => {
                let list = expect_movable_list(resolve_container(
                    doc,
                    target,
                    aliases,
                    Some(ContainerKind::MovableList),
                )?)?;

                list.set(*index, LoroValue::from(value))?;
            }

            LiveOp::MovableListMove { target, from, to } => {
                let list = expect_movable_list(resolve_container(
                    doc,
                    target,
                    aliases,
                    Some(ContainerKind::MovableList),
                )?)?;

                list.mov(*from, *to)?;
            }

            LiveOp::MovableListDelete { target, index, len } => {
                let list = expect_movable_list(resolve_container(
                    doc,
                    target,
                    aliases,
                    Some(ContainerKind::MovableList),
                )?)?;

                list.delete(*index, *len)?;
            }

            LiveOp::TreeCreate {
                target,
                client_ref,
                parent,
                index,
                meta: initial_meta,
            } => {
                let tree = expect_tree(resolve_container(
                    doc,
                    target,
                    aliases,
                    Some(ContainerKind::Tree),
                )?)?;

                let parent_id = parse_tree_parent(parent.as_deref(), aliases)?;

                let created = match index {
                    Some(idx) => tree.create_at(parent_id, *idx)?,
                    None => tree.create(parent_id)?,
                };

                let created_str = created.to_string();

                if let Some(temp_ref) = client_ref {
                    aliases.insert(temp_ref.clone(), created_str.clone());

                    meta.created_tree_nodes
                        .insert(temp_ref.clone(), created_str);
                }

                if let Some(entries) = initial_meta {
                    let node_meta = tree.get_meta(created)?;

                    for (key, value) in entries {
                        node_meta.insert(key, LoroValue::from(value))?;
                    }
                }
            }

            LiveOp::TreeMove {
                target,
                node_id,
                parent,
                index,
            } => {
                let tree = expect_tree(resolve_container(
                    doc,
                    target,
                    aliases,
                    Some(ContainerKind::Tree),
                )?)?;

                let target_id = parse_tree_id(node_id, aliases)?;
                let parent_id = parse_tree_parent(parent.as_deref(), aliases)?;

                match index {
                    Some(idx) => tree.mov_to(target_id, parent_id, *idx)?,
                    None => tree.mov(target_id, parent_id)?,
                }
            }

            LiveOp::TreeDelete { target, node_id } => {
                let tree = expect_tree(resolve_container(
                    doc,
                    target,
                    aliases,
                    Some(ContainerKind::Tree),
                )?)?;

                let target_id = parse_tree_id(node_id, aliases)?;

                tree.delete(target_id)?;
            }

            LiveOp::TextInsert {
                target,
                index,
                text,
            } => {
                let container = expect_text(resolve_container(
                    doc,
                    target,
                    aliases,
                    Some(ContainerKind::Text),
                )?)?;

                container.insert(*index, text)?;
            }

            LiveOp::TextDelete { target, index, len } => {
                let container = expect_text(resolve_container(
                    doc,
                    target,
                    aliases,
                    Some(ContainerKind::Text),
                )?)?;

                container.delete(*index, *len)?;
            }

            LiveOp::TextUpdate { target, text } => {
                let container = expect_text(resolve_container(
                    doc,
                    target,
                    aliases,
                    Some(ContainerKind::Text),
                )?)?;

                container
                    .update(text, UpdateOptions::default())
                    .map_err(|error| LiveCrdtError::InvalidOperation(anyhow::anyhow!("{error}")))?;
            }

            LiveOp::TextMark {
                target,
                start,
                end,
                key,
                value,
            } => {
                let container = expect_text(resolve_container(
                    doc,
                    target,
                    aliases,
                    Some(ContainerKind::Text),
                )?)?;

                container.mark(*start..*end, key, LoroValue::from(value))?;
            }

            LiveOp::TextUnmark {
                target,
                start,
                end,
                key,
            } => {
                let container = expect_text(resolve_container(
                    doc,
                    target,
                    aliases,
                    Some(ContainerKind::Text),
                )?)?;

                container.unmark(*start..*end, key)?;
            }

            LiveOp::CounterInc { target, delta } => {
                let counter = expect_counter(resolve_container(
                    doc,
                    target,
                    aliases,
                    Some(ContainerKind::Counter),
                )?)?;

                counter.increment(*delta)?;
            }
        }
    }

    Ok(meta)
}
