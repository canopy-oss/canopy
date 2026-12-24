use std::collections::{BTreeMap, HashMap};

use canopy_live_crdt::{LiveDiffBatch, LiveDiffOrigin, LiveDoc, LiveEphemeralStore, LiveOp};
use canopy_plugin::live::{
    LiveDiffEventPayload, LiveOpenResponse, LivePresenceEventPayload, LiveStateEventPayload,
    LiveSyncStateWire, LiveUndoRedoResponse,
};
use canopy_protocol::{LiveObjectId, LiveObjectName, PluginInstanceId, UserId};
use canopy_server_repositories::live_object::{
    LiveObjectCursor, LiveObjectPage, LiveObjectQuery, LiveObjectRecord,
};
use canopy_services::rpc::{
    LiveObjectMutateResult, LiveObjectReadResult, NewLiveObjectInput, NewNamedLiveObjectInput,
    PluginRuntimeError,
};
use chrono::Utc;
use serde_json::{Value, json};
use uuid::Uuid;

use super::runtime::DevWsMessage;

struct SandboxLiveHandle {
    handle_id: String,
    client_id: String,
    user_id: UserId,
    doc: LiveDoc,
}

struct SandboxLiveObject {
    record: LiveObjectRecord,
    doc: LiveDoc,
    presence: LiveEphemeralStore,
    handles: HashMap<String, SandboxLiveHandle>,
}

/// In-memory CRDT store powering LiveObjects and multi-tab sync in `canopy plugin dev`.
#[derive(Default)]
pub struct SandboxLiveStore {
    objects: HashMap<LiveObjectId, SandboxLiveObject>,
    by_name: HashMap<(PluginInstanceId, LiveObjectName), LiveObjectId>,
    handle_to_object: HashMap<String, LiveObjectId>,
}

impl SandboxLiveStore {
    pub fn clear(&mut self) {
        self.objects.clear();
        self.by_name.clear();
        self.handle_to_object.clear();
    }

    pub fn create(
        &mut self,
        instance_id: PluginInstanceId,
        actor_id: UserId,
        input: NewLiveObjectInput,
    ) -> Result<LiveObjectRecord, PluginRuntimeError> {
        if let Some(ref name) = input.name
            && self.by_name.contains_key(&(instance_id, name.clone()))
        {
            return Err(PluginRuntimeError::InvalidArgument(
                "live object with this name already exists".into(),
            ));
        }

        self.insert_object(instance_id, actor_id, input)
    }

    pub fn get_or_create(
        &mut self,
        instance_id: PluginInstanceId,
        actor_id: UserId,
        input: NewNamedLiveObjectInput,
    ) -> Result<LiveObjectRecord, PluginRuntimeError> {
        let map_key = (instance_id, input.name.clone());

        if let Some(existing_id) = self.by_name.get(&map_key)
            && let Some(entry) = self.objects.get(existing_id)
        {
            return Ok(entry.record.clone());
        }

        self.insert_object(
            instance_id,
            actor_id,
            NewLiveObjectInput {
                name: Some(input.name),
                kind: input.kind,
                initial: input.initial,
            },
        )
    }

    fn insert_object(
        &mut self,
        instance_id: PluginInstanceId,
        actor_id: UserId,
        input: NewLiveObjectInput,
    ) -> Result<LiveObjectRecord, PluginRuntimeError> {
        let mut doc = LiveDoc::new();

        let (latest_seq, byte_size) = if input.initial.is_empty() {
            (0, 0)
        } else {
            let commit = doc
                .apply_local_ops(&input.initial, None)
                .map_err(|err| PluginRuntimeError::InvalidArgument(err.to_string()))?;

            (1, commit.update_bytes.len() as u64)
        };

        let id = LiveObjectId::from(Uuid::new_v4());
        let now = Utc::now();

        let record = LiveObjectRecord {
            id,
            plugin_instance_id: instance_id,
            name: input.name.clone(),
            kind: input.kind,
            latest_seq,
            snapshot_seq: 0,
            byte_size,
            created_at: now,
            updated_at: now,
            created_by: actor_id,
            updated_by: actor_id,
        };

        if let Some(ref name) = input.name {
            self.by_name.insert((instance_id, name.clone()), id);
        }

        self.objects.insert(
            id,
            SandboxLiveObject {
                record: record.clone(),
                doc,
                presence: LiveEphemeralStore::default(),
                handles: HashMap::new(),
            },
        );

        Ok(record)
    }

    pub fn get(&self, instance_id: PluginInstanceId, id: LiveObjectId) -> Option<LiveObjectRecord> {
        self.objects
            .get(&id)
            .filter(|entry| entry.record.plugin_instance_id == instance_id)
            .map(|entry| entry.record.clone())
    }

    pub fn get_by_name(
        &self,
        instance_id: PluginInstanceId,
        name: &LiveObjectName,
    ) -> Option<LiveObjectRecord> {
        let id = self.by_name.get(&(instance_id, name.clone()))?;

        self.get(instance_id, *id)
    }

    pub fn list(&self, instance_id: PluginInstanceId, query: LiveObjectQuery) -> LiveObjectPage {
        let mut items: Vec<LiveObjectRecord> = self
            .objects
            .values()
            .map(|entry| &entry.record)
            .filter(|record| record.plugin_instance_id == instance_id)
            .filter(|record| query.kind.as_ref().is_none_or(|kind| record.kind == *kind))
            .cloned()
            .collect();

        items.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));

        if let Some(after) = query.after {
            items.retain(|rec| (rec.created_at, rec.id) > (after.created_at, after.id));
        }

        let limit = usize::from(query.limit.get());
        let has_more = items.len() > limit;
        items.truncate(limit);

        let next = has_more
            .then(|| items.last().map(LiveObjectCursor::from))
            .flatten();

        LiveObjectPage {
            objects: items,
            next,
        }
    }

    pub fn delete(
        &mut self,
        instance_id: PluginInstanceId,
        id: LiveObjectId,
    ) -> (Option<LiveObjectRecord>, Vec<DevWsMessage>) {
        let belongs = self
            .objects
            .get(&id)
            .is_some_and(|entry| entry.record.plugin_instance_id == instance_id);

        if !belongs {
            return (None, Vec::new());
        }

        let Some(removed) = self.objects.remove(&id) else {
            return (None, Vec::new());
        };

        if let Some(ref name) = removed.record.name {
            self.by_name.remove(&(instance_id, name.clone()));
        }

        let mut messages = Vec::with_capacity(removed.handles.len());

        for (handle_id, handle) in removed.handles {
            self.handle_to_object.remove(&handle_id);

            messages.push(DevWsMessage::LiveState {
                client_id: handle.client_id,
                payload: LiveStateEventPayload {
                    handle_id,
                    state: LiveSyncStateWire::Closed,
                    writable: false,
                    pending_writes: false,
                    can_undo: false,
                    can_redo: false,
                    error: Some("live object deleted".into()),
                },
            });
        }

        (Some(removed.record), messages)
    }

    pub fn delete_for_instance(&mut self, instance_id: PluginInstanceId) -> Vec<DevWsMessage> {
        let ids: Vec<LiveObjectId> = self
            .objects
            .iter()
            .filter(|(_, entry)| entry.record.plugin_instance_id == instance_id)
            .map(|(&id, _)| id)
            .collect();

        let mut messages = Vec::new();

        for id in ids {
            let (_, removed_msgs) = self.delete(instance_id, id);
            messages.extend(removed_msgs);
        }

        messages
    }

    pub fn read(
        &self,
        instance_id: PluginInstanceId,
        id: LiveObjectId,
    ) -> Option<LiveObjectReadResult> {
        let entry = self
            .objects
            .get(&id)
            .filter(|entry| entry.record.plugin_instance_id == instance_id)?;

        Some(LiveObjectReadResult {
            id,
            seq: entry.record.latest_seq,
            value: entry.doc.to_json(),
        })
    }

    pub fn mutate_from_server(
        &mut self,
        instance_id: PluginInstanceId,
        actor_id: UserId,
        id: LiveObjectId,
        ops: &[LiveOp],
    ) -> Result<(LiveObjectMutateResult, Vec<DevWsMessage>), PluginRuntimeError> {
        let Some(entry) = self
            .objects
            .get_mut(&id)
            .filter(|entry| entry.record.plugin_instance_id == instance_id)
        else {
            return Err(PluginRuntimeError::InvalidArgument(
                "live object not found".into(),
            ));
        };

        let commit = entry
            .doc
            .apply_local_ops(ops, None)
            .map_err(|err| PluginRuntimeError::InvalidArgument(err.to_string()))?;

        let mut messages = Vec::new();

        if !commit.update_bytes.is_empty() {
            entry.record.latest_seq += 1;
            entry.record.byte_size = entry
                .record
                .byte_size
                .saturating_add(commit.update_bytes.len() as u64);
            entry.record.updated_at = Utc::now();
            entry.record.updated_by = actor_id;

            for handle in entry.handles.values_mut() {
                if let Ok(diffs) = handle.doc.import_remote(&commit.update_bytes) {
                    for batch in diffs {
                        messages.push(DevWsMessage::LiveDiff {
                            client_id: handle.client_id.clone(),
                            payload: LiveDiffEventPayload {
                                handle_id: handle.handle_id.clone(),
                                batch,
                                created_tree_nodes: HashMap::new(),
                                reset_snapshot: None,
                                can_undo: handle.doc.can_undo(),
                                can_redo: handle.doc.can_redo(),
                            },
                        });
                    }
                }
            }
        }

        Ok((
            LiveObjectMutateResult {
                seq: entry.record.latest_seq,
                created_tree_nodes: commit.meta.created_tree_nodes,
            },
            messages,
        ))
    }

    pub fn open_handle(
        &mut self,
        client_id: String,
        user_id: UserId,
        object_id: LiveObjectId,
        requested_handle_id: Option<String>,
    ) -> Result<LiveOpenResponse, String> {
        let Some(entry) = self.objects.get_mut(&object_id) else {
            return Err("NOT_FOUND: live object not found".into());
        };

        let mut replica = LiveDoc::new();

        let snapshot_bytes = entry
            .doc
            .export_snapshot()
            .map_err(|err| format!("INTERNAL: {err}"))?;

        if !snapshot_bytes.is_empty() {
            replica
                .hydrate(&snapshot_bytes)
                .map_err(|err| format!("INTERNAL: {err}"))?;
        }

        let handle_id = requested_handle_id
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| Uuid::new_v4().to_string());

        if self.handle_to_object.contains_key(&handle_id) {
            return Err("INVALID_ARGUMENT: live handle id already in use".into());
        }

        let response = LiveOpenResponse {
            handle_id: handle_id.clone(),
            object_id: object_id.to_string(),
            writable: true,
            pending_writes: false,
            seq: entry.record.latest_seq,
            sync_state: LiveSyncStateWire::Synced,
            snapshot: replica.to_json(),
            presence: entry.presence.states(),
            can_undo: replica.can_undo(),
            can_redo: replica.can_redo(),
        };

        entry.handles.insert(
            handle_id.clone(),
            SandboxLiveHandle {
                handle_id: handle_id.clone(),
                client_id,
                user_id,
                doc: replica,
            },
        );

        self.handle_to_object.insert(handle_id, object_id);

        Ok(response)
    }

    pub fn close_handle(&mut self, handle_id: &str) -> Vec<DevWsMessage> {
        let Some(object_id) = self.handle_to_object.remove(handle_id) else {
            return Vec::new();
        };

        let Some(entry) = self.objects.get_mut(&object_id) else {
            return Vec::new();
        };

        let Some(removed) = entry.handles.remove(handle_id) else {
            return Vec::new();
        };

        let peer_key = presence_key(removed.user_id, &removed.handle_id);
        let _ = entry.presence.delete(&peer_key);

        presence_messages(entry)
    }

    pub fn close_client(&mut self, client_id: &str) -> Vec<DevWsMessage> {
        let handle_ids: Vec<String> = self
            .objects
            .values()
            .flat_map(|entry| entry.handles.values())
            .filter(|handle| handle.client_id == client_id)
            .map(|handle| handle.handle_id.clone())
            .collect();

        let mut messages = Vec::new();

        for handle_id in handle_ids {
            messages.extend(self.close_handle(&handle_id));
        }

        messages
    }

    pub fn mutate_handle(
        &mut self,
        handle_id: &str,
        ops: &[LiveOp],
        undo_group: Option<&str>,
    ) -> Result<Vec<DevWsMessage>, String> {
        let Some(&object_id) = self.handle_to_object.get(handle_id) else {
            return Err("NOT_FOUND: live handle not found".into());
        };

        let Some(entry) = self.objects.get_mut(&object_id) else {
            return Err("NOT_FOUND: live object not found".into());
        };

        let (commit, actor_id, caller_client_id, can_undo, can_redo) = {
            let Some(handle) = entry.handles.get_mut(handle_id) else {
                return Err("NOT_FOUND: live handle not found".into());
            };

            let commit = handle
                .doc
                .apply_local_ops(ops, undo_group)
                .map_err(|err| format!("INVALID_ARGUMENT: {err}"))?;

            (
                commit,
                handle.user_id,
                handle.client_id.clone(),
                handle.doc.can_undo(),
                handle.doc.can_redo(),
            )
        };

        let mut messages = Vec::new();

        if !commit.meta.created_tree_nodes.is_empty() {
            messages.push(DevWsMessage::LiveDiff {
                client_id: caller_client_id.clone(),
                payload: LiveDiffEventPayload {
                    handle_id: handle_id.to_owned(),
                    batch: LiveDiffBatch {
                        origin: LiveDiffOrigin::Reconcile,
                        diffs: Vec::new(),
                    },
                    created_tree_nodes: commit.meta.created_tree_nodes,
                    reset_snapshot: None,
                    can_undo,
                    can_redo,
                },
            });
        }

        messages.push(DevWsMessage::LiveState {
            client_id: caller_client_id,
            payload: LiveStateEventPayload {
                handle_id: handle_id.to_owned(),
                state: LiveSyncStateWire::Synced,
                writable: true,
                pending_writes: false,
                can_undo,
                can_redo,
                error: None,
            },
        });

        if !commit.update_bytes.is_empty() {
            let _ = entry.doc.import_remote(&commit.update_bytes);
            entry.record.latest_seq += 1;
            entry.record.byte_size = entry
                .record
                .byte_size
                .saturating_add(commit.update_bytes.len() as u64);
            entry.record.updated_at = Utc::now();
            entry.record.updated_by = actor_id;

            for (other_id, other) in &mut entry.handles {
                if other_id == handle_id {
                    continue;
                }

                if let Ok(diffs) = other.doc.import_remote(&commit.update_bytes) {
                    for batch in diffs {
                        messages.push(DevWsMessage::LiveDiff {
                            client_id: other.client_id.clone(),
                            payload: LiveDiffEventPayload {
                                handle_id: other.handle_id.clone(),
                                batch,
                                created_tree_nodes: HashMap::new(),
                                reset_snapshot: None,
                                can_undo: other.doc.can_undo(),
                                can_redo: other.doc.can_redo(),
                            },
                        });
                    }
                }
            }
        }

        Ok(messages)
    }

    pub fn undo_redo_handle(
        &mut self,
        handle_id: &str,
        is_undo: bool,
    ) -> Result<(LiveUndoRedoResponse, Vec<DevWsMessage>), String> {
        let Some(&object_id) = self.handle_to_object.get(handle_id) else {
            return Err("NOT_FOUND: live handle not found".into());
        };

        let Some(entry) = self.objects.get_mut(&object_id) else {
            return Err("NOT_FOUND: live object not found".into());
        };

        let (outcome, actor_id, caller_client_id, can_undo, can_redo) = {
            let Some(handle) = entry.handles.get_mut(handle_id) else {
                return Err("NOT_FOUND: live handle not found".into());
            };

            let outcome = if is_undo {
                handle.doc.undo()
            } else {
                handle.doc.redo()
            }
            .map_err(|err| format!("INTERNAL: {err}"))?;

            (
                outcome,
                handle.user_id,
                handle.client_id.clone(),
                handle.doc.can_undo(),
                handle.doc.can_redo(),
            )
        };

        let mut messages = Vec::new();
        let applied = outcome.is_some();

        if let Some((update_bytes, local_diffs)) = outcome {
            for batch in local_diffs {
                messages.push(DevWsMessage::LiveDiff {
                    client_id: caller_client_id.clone(),
                    payload: LiveDiffEventPayload {
                        handle_id: handle_id.to_owned(),
                        batch,
                        created_tree_nodes: HashMap::new(),
                        reset_snapshot: None,
                        can_undo,
                        can_redo,
                    },
                });
            }

            let _ = entry.doc.import_remote(&update_bytes);
            entry.record.latest_seq += 1;
            entry.record.updated_at = Utc::now();
            entry.record.updated_by = actor_id;

            for (other_id, other) in &mut entry.handles {
                if other_id == handle_id {
                    continue;
                }

                if let Ok(diffs) = other.doc.import_remote(&update_bytes) {
                    for batch in diffs {
                        messages.push(DevWsMessage::LiveDiff {
                            client_id: other.client_id.clone(),
                            payload: LiveDiffEventPayload {
                                handle_id: other.handle_id.clone(),
                                batch,
                                created_tree_nodes: HashMap::new(),
                                reset_snapshot: None,
                                can_undo: other.doc.can_undo(),
                                can_redo: other.doc.can_redo(),
                            },
                        });
                    }
                }
            }
        }

        Ok((
            LiveUndoRedoResponse {
                applied,
                can_undo,
                can_redo,
            },
            messages,
        ))
    }

    pub fn set_presence(
        &mut self,
        handle_id: &str,
        state: &Value,
    ) -> Result<Vec<DevWsMessage>, String> {
        let Some(&object_id) = self.handle_to_object.get(handle_id) else {
            return Err("NOT_FOUND: live handle not found".into());
        };

        let Some(entry) = self.objects.get_mut(&object_id) else {
            return Err("NOT_FOUND: live object not found".into());
        };

        let Some(handle) = entry.handles.get(handle_id) else {
            return Err("NOT_FOUND: live handle not found".into());
        };

        let peer_key = presence_key(handle.user_id, handle_id);

        if state.is_null() {
            let _ = entry.presence.delete(&peer_key);
        } else {
            entry
                .presence
                .set(&peer_key, state)
                .map_err(|err| format!("INVALID_ARGUMENT: {err}"))?;
        }

        Ok(presence_messages(entry))
    }

    pub fn debug_snapshot(&self) -> Vec<Value> {
        let mut out: Vec<Value> = self
            .objects
            .values()
            .map(|entry| {
                json!({
                    "id": entry.record.id.to_string(),
                    "pluginInstanceId": entry.record.plugin_instance_id.to_string(),
                    "name": entry.record.name.as_ref().map(|name| name.as_str()),
                    "kind": entry.record.kind.as_str(),
                    "latestSeq": entry.record.latest_seq,
                    "openHandles": entry.handles.len(),
                    "presence": entry.presence.states(),
                    "value": entry.doc.to_json(),
                })
            })
            .collect();

        out.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));

        out
    }
}

fn presence_key(user_id: UserId, handle_id: &str) -> String {
    format!("{user_id}:{handle_id}")
}

fn presence_messages(entry: &SandboxLiveObject) -> Vec<DevWsMessage> {
    let peers: BTreeMap<String, Value> = entry.presence.states();

    entry
        .handles
        .values()
        .map(|handle| DevWsMessage::LivePresence {
            client_id: handle.client_id.clone(),
            payload: LivePresenceEventPayload {
                handle_id: handle.handle_id.clone(),
                peers: peers.clone(),
            },
        })
        .collect()
}
