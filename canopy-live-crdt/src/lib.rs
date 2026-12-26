//! CRDT engine, typed operations, structural diffs, undo manager, and ephemeral state for Canopy LiveObjects.

use std::{
    borrow::Cow,
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use loro::{CommitOptions, ExportMode, LoroDoc, Subscription, UndoManager, VersionVector};
use serde_json::Value;

pub mod address;
pub mod diff;
pub mod ops;
pub mod value;

#[cfg(test)]
mod tests;

pub use address::{ContainerAddress, ContainerKind, PathSegment};
pub use diff::{
    LiveContainerDiff, LiveDiffBatch, LiveDiffKind, LiveDiffOrigin, LiveListDiffItem,
    LiveTextDelta, LiveTreeDiffItem,
};
pub use ops::{AppliedOpsMeta, LiveOp, TempTreeIdMap};
pub use value::LiveValue;

/// Wire format header identifying CRDT v1 binary snapshots and updates.
pub const ENGINE_TAG_LORO_V1: u8 = 0x01;

/// Default merge window in milliseconds for grouping consecutive undo steps.
const DEFAULT_UNDO_MERGE_INTERVAL_MS: i64 = 500;

/// Default expiration timeout in milliseconds for ephemeral presence entries.
const DEFAULT_EPHEMERAL_TIMEOUT_MS: i64 = 30_000;

/// Errors returned by [`LiveDoc`] and [`LiveEphemeralStore`] operations.
#[derive(Debug, thiserror::Error)]
pub enum LiveCrdtError {
    #[error("unsupported CRDT engine header: {0:#x}")]
    UnsupportedEngine(u8),
    #[error("invalid CRDT payload: {0}")]
    InvalidPayload(#[source] anyhow::Error),
    #[error("invalid CRDT operation: {0}")]
    InvalidOperation(#[source] anyhow::Error),
}

impl From<loro::LoroError> for LiveCrdtError {
    fn from(error: loro::LoroError) -> Self {
        Self::InvalidPayload(error.into())
    }
}

impl From<loro::LoroEncodeError> for LiveCrdtError {
    fn from(error: loro::LoroEncodeError) -> Self {
        Self::InvalidPayload(error.into())
    }
}

/// Sync payload returned by [`LiveDoc::export_sync_payload`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveSyncPayload {
    /// Incremental CRDT updates applying cleanly onto the peer's existing document.
    Delta(Vec<u8>),
    /// Full snapshot requiring the peer to hydrate a fresh replica when behind a shallow frontier.
    FullSnapshot(Vec<u8>),
}

impl LiveSyncPayload {
    /// Returns the encoded engine-framed bytes.
    pub fn bytes(&self) -> &[u8] {
        match self {
            Self::Delta(bytes) | Self::FullSnapshot(bytes) => bytes,
        }
    }

    /// Consumes the payload and returns `(bytes, is_reset)`.
    pub fn into_parts(self) -> (Vec<u8>, bool) {
        match self {
            Self::Delta(bytes) => (bytes, false),
            Self::FullSnapshot(bytes) => (bytes, true),
        }
    }
}

/// Encoded delta bytes and emitted diffs produced by [`LiveDoc::undo`] or [`LiveDoc::redo`].
pub type UndoRedoDelta = (Vec<u8>, Vec<LiveDiffBatch>);

/// Wraps raw CRDT bytes with the [`ENGINE_TAG_LORO_V1`] header.
fn wrap_engine_header(mut bytes: Vec<u8>) -> Vec<u8> {
    let mut framed = Vec::with_capacity(bytes.len() + 1);
    framed.push(ENGINE_TAG_LORO_V1);
    framed.append(&mut bytes);

    framed
}

/// Validates and strips the [`ENGINE_TAG_LORO_V1`] header from binary CRDT bytes.
fn strip_engine_header(bytes: &[u8]) -> Result<&[u8], LiveCrdtError> {
    let Some((&tag, payload)) = bytes.split_first() else {
        return Err(LiveCrdtError::InvalidPayload(anyhow::anyhow!(
            "empty CRDT payload"
        )));
    };

    if tag != ENGINE_TAG_LORO_V1 {
        return Err(LiveCrdtError::UnsupportedEngine(tag));
    }

    Ok(payload)
}

/// Result of applying local structured operations to a [`LiveDoc`].
#[derive(Debug, Clone)]
pub struct LocalCommitResult {
    /// Engine-framed binary CRDT delta, or empty when no change occurred.
    pub update_bytes: Vec<u8>,
    /// Newly resolved optimistic tree node identifiers from this batch.
    pub meta: AppliedOpsMeta,
    /// Fine-grained diffs produced by this commit.
    pub diffs: Vec<LiveDiffBatch>,
}

/// CRDT document replica with local undo/redo and diff tracking.
pub struct LiveDoc {
    doc: Arc<LoroDoc>,
    undo: UndoManager,
    aliases: TempTreeIdMap,
    pending_diffs: Arc<Mutex<Vec<LiveDiffBatch>>>,
    _subscription: Subscription,
}

impl Default for LiveDoc {
    fn default() -> Self {
        Self::new()
    }
}

impl LiveDoc {
    /// Creates an empty [`LiveDoc`] with undo tracking excluding remote imports.
    pub fn new() -> Self {
        let doc = Arc::new(LoroDoc::new());

        let mut undo = UndoManager::new(&doc);
        undo.set_merge_interval(DEFAULT_UNDO_MERGE_INTERVAL_MS);
        undo.add_exclude_origin_prefix("remote");

        let pending_diffs = Arc::new(Mutex::new(Vec::new()));
        let diffs_sink = Arc::clone(&pending_diffs);
        let doc_for_sub = Arc::clone(&doc);

        let subscription = doc.subscribe_root(Arc::new(move |event| {
            let batch = diff::convert_diff_event(&doc_for_sub, &event);

            if !batch.diffs.is_empty() {
                diffs_sink
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .push(batch);
            }
        }));

        Self {
            doc,
            undo,
            aliases: TempTreeIdMap::default(),
            pending_diffs,
            _subscription: subscription,
        }
    }

    /// Creates a [`LiveDoc`] with a deterministic peer identifier.
    pub fn with_peer_id(peer_id: u64) -> Result<Self, LiveCrdtError> {
        let doc = Self::new();
        doc.doc.set_peer_id(peer_id)?;

        Ok(doc)
    }

    /// Returns this replica's peer identifier.
    pub fn peer_id(&self) -> u64 {
        self.doc.peer_id()
    }

    /// Returns whether this replica's history was truncated by shallow compaction.
    pub fn is_shallow(&self) -> bool {
        self.doc.is_shallow()
    }

    /// Validates the engine header and CRDT payload metadata.
    pub fn validate_bytes(bytes: &[u8]) -> Result<(), LiveCrdtError> {
        let payload = strip_engine_header(bytes)?;

        LoroDoc::decode_import_blob_meta(payload, true)?;

        Ok(())
    }

    /// Imports an engine-framed snapshot or update payload as a remote change and returns its fine-grained diffs.
    pub fn import_remote(&mut self, bytes: &[u8]) -> Result<Vec<LiveDiffBatch>, LiveCrdtError> {
        let payload = strip_engine_header(bytes)?;

        self.drain_diffs();
        self.doc.import_with(payload, "remote")?;

        Ok(self.drain_diffs())
    }

    /// Imports an engine-framed snapshot or update payload without recording undo history.
    pub fn hydrate(&mut self, bytes: &[u8]) -> Result<(), LiveCrdtError> {
        let payload = strip_engine_header(bytes)?;

        self.drain_diffs();
        self.doc.import_with(payload, "remote")?;
        self.drain_diffs();

        Ok(())
    }

    /// Applies structured [`LiveOp`] mutations locally, commits them, and returns the encoded delta bytes.
    pub fn apply_local_ops(
        &mut self,
        ops: &[LiveOp],
        undo_group: Option<&str>,
    ) -> Result<LocalCommitResult, LiveCrdtError> {
        ops::validate_ops(&self.doc, ops, &self.aliases)?;

        let before = self.doc.oplog_vv();
        let mut staged_aliases = self.aliases.clone();

        self.drain_diffs();

        let meta = ops::apply_ops(&self.doc, ops, &mut staged_aliases)?;
        self.aliases = staged_aliases;

        let origin = undo_group
            .map(|group| format!("local:{group}"))
            .unwrap_or_else(|| "local".to_owned());

        let mut options = CommitOptions::new();
        options.origin = Some(origin.into());

        self.doc.commit_with(options);

        let after = self.doc.oplog_vv();
        let diffs = self.drain_diffs();

        let update_bytes = if before == after {
            Vec::new()
        } else {
            let raw = self.doc.export(ExportMode::updates(&before))?;

            wrap_engine_header(raw)
        };

        Ok(LocalCommitResult {
            update_bytes,
            meta,
            diffs,
        })
    }

    /// Undoes the most recent local transaction group and returns any emitted delta bytes and diffs.
    pub fn undo(&mut self) -> Result<Option<UndoRedoDelta>, LiveCrdtError> {
        let before = self.doc.oplog_vv();

        self.drain_diffs();

        let applied = self.undo.undo()?;

        if !applied {
            self.drain_diffs();

            return Ok(None);
        }

        let mut diffs = self.drain_diffs();

        for batch in &mut diffs {
            batch.origin = LiveDiffOrigin::Undo;
        }

        let raw = self.doc.export(ExportMode::updates(&before))?;

        Ok(Some((wrap_engine_header(raw), diffs)))
    }

    /// Redoes the most recently undone local transaction group and returns any emitted delta bytes and diffs.
    pub fn redo(&mut self) -> Result<Option<UndoRedoDelta>, LiveCrdtError> {
        let before = self.doc.oplog_vv();

        self.drain_diffs();

        let applied = self.undo.redo()?;

        if !applied {
            self.drain_diffs();

            return Ok(None);
        }

        let mut diffs = self.drain_diffs();

        for batch in &mut diffs {
            batch.origin = LiveDiffOrigin::Redo;
        }

        let raw = self.doc.export(ExportMode::updates(&before))?;

        Ok(Some((wrap_engine_header(raw), diffs)))
    }

    /// Returns whether local undo has at least one recorded step.
    pub fn can_undo(&self) -> bool {
        self.undo.can_undo()
    }

    /// Returns whether local redo has at least one recorded step.
    pub fn can_redo(&self) -> bool {
        self.undo.can_redo()
    }

    /// Encodes the document's current version vector.
    pub fn encode_version_vector(&self) -> Vec<u8> {
        self.doc.oplog_vv().encode()
    }

    /// Exports a full-history engine-framed snapshot.
    pub fn export_snapshot(&self) -> Result<Vec<u8>, LiveCrdtError> {
        let raw = self.doc.export(ExportMode::Snapshot)?;

        Ok(wrap_engine_header(raw))
    }

    /// Exports a state-only shallow snapshot.
    pub fn export_shallow_snapshot(&self) -> Result<Vec<u8>, LiveCrdtError> {
        let raw = self.doc.export(ExportMode::StateOnly(None))?;

        Ok(wrap_engine_header(raw))
    }

    /// Exports missing updates relative to a peer's encoded version vector, or a full snapshot when required.
    pub fn export_sync_payload(
        &self,
        remote_version_vector: &[u8],
    ) -> Result<LiveSyncPayload, LiveCrdtError> {
        if remote_version_vector.is_empty() {
            return Ok(LiveSyncPayload::FullSnapshot(self.export_snapshot()?));
        }

        let vv = VersionVector::decode(remote_version_vector)
            .map_err(|error| LiveCrdtError::InvalidPayload(error.into()))?;

        if self.doc.is_shallow() {
            let shallow_vv = self.doc.shallow_since_vv().to_vv();

            if !vv.includes_vv(&shallow_vv) {
                return Ok(LiveSyncPayload::FullSnapshot(self.export_snapshot()?));
            }
        }

        match self.doc.export(ExportMode::Updates {
            from: Cow::Borrowed(&vv),
        }) {
            Ok(raw) => Ok(LiveSyncPayload::Delta(wrap_engine_header(raw))),
            Err(_) => Ok(LiveSyncPayload::FullSnapshot(self.export_snapshot()?)),
        }
    }

    /// Materializes the entire document state into a [`LiveValue`].
    pub fn to_value(&self) -> LiveValue {
        LiveValue::from(&self.doc.get_deep_value())
    }

    /// Materializes the entire document state into a JSON value.
    pub fn to_json(&self) -> Value {
        self.to_value().into()
    }

    /// Returns the map of optimistic client tree refs resolved on this replica.
    pub fn tree_aliases(&self) -> &TempTreeIdMap {
        &self.aliases
    }

    fn drain_diffs(&self) -> Vec<LiveDiffBatch> {
        let mut guard = self
            .pending_diffs
            .lock()
            .unwrap_or_else(|error| error.into_inner());

        std::mem::take(&mut *guard)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(target_arch = "wasm32")]
fn now_ms() -> i64 {
    js_sys::Date::now() as i64
}

#[derive(Debug, Clone)]
struct EphemeralEntry {
    rev: u64,
    value: Option<Value>,
    updated_ms: i64,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct EncodedEphemeralEntry {
    k: String,
    r: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    v: Option<Value>,
}

/// Monotonic revision-ordered TTL ephemeral state store.
pub struct LiveEphemeralStore {
    timeout_ms: i64,
    entries: Mutex<BTreeMap<String, EphemeralEntry>>,
}

impl Default for LiveEphemeralStore {
    fn default() -> Self {
        Self::new(DEFAULT_EPHEMERAL_TIMEOUT_MS)
    }
}

impl LiveEphemeralStore {
    /// Creates an ephemeral state store with entries expiring after `timeout_ms` milliseconds.
    pub fn new(timeout_ms: i64) -> Self {
        Self {
            timeout_ms: timeout_ms.max(0),
            entries: Mutex::new(BTreeMap::new()),
        }
    }

    /// Sets a JSON presence value for `key` and returns its encoded binary update.
    pub fn set(&self, key: &str, value: &Value) -> Result<Vec<u8>, LiveCrdtError> {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let next_rev = entries
            .get(key)
            .map(|entry| entry.rev.saturating_add(1))
            .unwrap_or(1);

        entries.insert(
            key.to_owned(),
            EphemeralEntry {
                rev: next_rev,
                value: Some(value.clone()),
                updated_ms: now_ms(),
            },
        );

        let batch = vec![EncodedEphemeralEntry {
            k: key.to_owned(),
            r: next_rev,
            v: Some(value.clone()),
        }];

        serde_json::to_vec(&batch).map_err(|error| LiveCrdtError::InvalidPayload(error.into()))
    }

    /// Removes `key` from ephemeral state and returns the tombstone binary update.
    pub fn delete(&self, key: &str) -> Vec<u8> {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let next_rev = entries
            .get(key)
            .map(|entry| entry.rev.saturating_add(1))
            .unwrap_or(1);

        entries.insert(
            key.to_owned(),
            EphemeralEntry {
                rev: next_rev,
                value: None,
                updated_ms: now_ms(),
            },
        );

        let batch = vec![EncodedEphemeralEntry {
            k: key.to_owned(),
            r: next_rev,
            v: None,
        }];

        serde_json::to_vec(&batch).unwrap_or_default()
    }

    /// Encodes all active (non-expired, non-deleted) ephemeral entries.
    pub fn encode_all(&self) -> Vec<u8> {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        evict_expired(&mut entries, self.timeout_ms, now_ms());

        let batch: Vec<EncodedEphemeralEntry> = entries
            .iter()
            .filter_map(|(key, entry)| {
                entry.value.as_ref().map(|val| EncodedEphemeralEntry {
                    k: key.clone(),
                    r: entry.rev,
                    v: Some(val.clone()),
                })
            })
            .collect();

        if batch.is_empty() {
            return Vec::new();
        }

        serde_json::to_vec(&batch).unwrap_or_default()
    }

    /// Applies an encoded binary ephemeral update from a peer.
    pub fn apply(&self, bytes: &[u8]) -> Result<(), LiveCrdtError> {
        if bytes.is_empty() {
            return Ok(());
        }

        let batch: Vec<EncodedEphemeralEntry> = serde_json::from_slice(bytes)
            .map_err(|error| LiveCrdtError::InvalidPayload(error.into()))?;

        let now = now_ms();

        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        for item in batch {
            let accept = entries
                .get(&item.k)
                .is_none_or(|existing| item.r > existing.rev);

            if accept {
                entries.insert(
                    item.k,
                    EphemeralEntry {
                        rev: item.r,
                        value: item.v,
                        updated_ms: now,
                    },
                );
            }
        }

        Ok(())
    }

    /// Removes expired entries and returns whether any active peer state was evicted.
    pub fn remove_outdated(&self) -> bool {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        evict_expired(&mut entries, self.timeout_ms, now_ms())
    }

    /// Removes expired entries and returns all currently active presence states as JSON.
    pub fn states(&self) -> BTreeMap<String, Value> {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        evict_expired(&mut entries, self.timeout_ms, now_ms());

        entries
            .iter()
            .filter_map(|(key, entry)| entry.value.as_ref().map(|val| (key.clone(), val.clone())))
            .collect()
    }
}

fn evict_expired(
    entries: &mut BTreeMap<String, EphemeralEntry>,
    timeout_ms: i64,
    now: i64,
) -> bool {
    let mut removed_active = false;

    entries.retain(|_, entry| {
        let expired = now.saturating_sub(entry.updated_ms) > timeout_ms;

        if expired && entry.value.is_some() {
            removed_active = true;
        }

        !expired
    });

    removed_active
}
