//! Ref-counted local CRDT replica coordinator with one reconnecting `/api/live/{id}/ws` socket per LiveObject.

use std::{
    collections::{BTreeMap, HashMap},
    pin::pin,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use backon::{DefaultSleeper, ExponentialBuilder, Retryable, Sleeper};
use canopy_api_client::{AUTH_ERROR_PREFIX, CanopyApi};
use canopy_live_crdt::{LiveDiffBatch, LiveDiffOrigin, LiveDoc, LiveEphemeralStore, LiveOp};
use canopy_protocol::{
    LiveCloseReason, LiveErrorCode, LiveObjectId,
    live::{LiveClientMessage, LiveOpenSync, LiveServerMessage},
};
use futures::{
    SinkExt, StreamExt,
    channel::{mpsc, oneshot},
    future::{AbortHandle, Abortable, Either, select},
};
use parking_lot::Mutex;
use serde_json::Value;
use uuid::Uuid;

use super::{
    LiveConnector, LiveHandleEvent, LiveHandleStream, LiveObjectError, LiveOpenSnapshot,
    LiveSyncState, LiveUndoRedoOutcome,
};

const INITIAL_RECONNECT_DELAY: Duration = Duration::from_secs(1);
const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(30);
const PRESENCE_SWEEP_INTERVAL: Duration = Duration::from_secs(5);

struct PendingTx {
    payload: Vec<u8>,
    sent_gen: Option<u64>,
}

struct LiveDocSession {
    doc: LiveDoc,
    presence: LiveEphemeralStore,
    seq: u64,
    writable: bool,
    sync_state: LiveSyncState,
    hydrated: bool,
    fetching_snapshot: bool,
    buffered_updates: Vec<(u64, Vec<u8>)>,
    pending_txs: BTreeMap<u32, PendingTx>,
    handles: HashMap<String, mpsc::UnboundedSender<LiveHandleEvent>>,
    open_waiters: Vec<(
        String,
        oneshot::Sender<Result<LiveOpenSnapshot, LiveObjectError>>,
    )>,
    outbound: Option<mpsc::UnboundedSender<LiveClientMessage>>,
    active_loop: Option<AbortHandle>,
    connection_gen: u64,
}

impl LiveDocSession {
    fn new() -> Self {
        Self {
            doc: LiveDoc::new(),
            presence: LiveEphemeralStore::default(),
            seq: 0,
            writable: false,
            sync_state: LiveSyncState::Loading,
            hydrated: false,
            fetching_snapshot: false,
            buffered_updates: Vec::new(),
            pending_txs: BTreeMap::new(),
            handles: HashMap::new(),
            open_waiters: Vec::new(),
            outbound: None,
            active_loop: None,
            connection_gen: 0,
        }
    }

    fn snapshot_for(&self, handle_id: String, object_id: LiveObjectId) -> LiveOpenSnapshot {
        LiveOpenSnapshot {
            handle_id,
            object_id,
            writable: self.writable,
            pending_writes: !self.pending_txs.is_empty(),
            seq: self.seq,
            sync_state: self.sync_state,
            snapshot: self.doc.to_json(),
            presence: self.presence.states(),
            can_undo: self.doc.can_undo(),
            can_redo: self.doc.can_redo(),
        }
    }

    fn broadcast_state(&self, error: Option<String>) {
        let event = LiveHandleEvent::State {
            state: self.sync_state,
            writable: self.writable,
            pending_writes: !self.pending_txs.is_empty(),
            can_undo: self.doc.can_undo(),
            can_redo: self.doc.can_redo(),
            error,
        };

        for tx in self.handles.values() {
            let _ = tx.unbounded_send(event.clone());
        }
    }

    fn broadcast_reset(&self) {
        let event = LiveHandleEvent::Reset {
            snapshot: self.doc.to_json(),
            presence: self.presence.states(),
            writable: self.writable,
            pending_writes: !self.pending_txs.is_empty(),
            can_undo: self.doc.can_undo(),
            can_redo: self.doc.can_redo(),
        };

        for tx in self.handles.values() {
            let _ = tx.unbounded_send(event.clone());
        }
    }

    fn broadcast_presence(&self) {
        let event = LiveHandleEvent::Presence {
            peers: self.presence.states(),
        };

        for tx in self.handles.values() {
            let _ = tx.unbounded_send(event.clone());
        }
    }

    fn broadcast_diffs(
        &self,
        diffs: Vec<LiveDiffBatch>,
        exclude_handle: Option<&str>,
        created_tree_nodes: HashMap<String, String>,
    ) {
        let can_undo = self.doc.can_undo();
        let can_redo = self.doc.can_redo();

        for batch in diffs {
            for (handle_id, tx) in &self.handles {
                if exclude_handle.is_some_and(|ex| ex == handle_id) {
                    continue;
                }

                let _ = tx.unbounded_send(LiveHandleEvent::Diff {
                    batch: batch.clone(),
                    created_tree_nodes: created_tree_nodes.clone(),
                    can_undo,
                    can_redo,
                });
            }
        }
    }
}

#[derive(Default)]
struct LiveClientState {
    sessions: HashMap<LiveObjectId, LiveDocSession>,
    handle_to_object: HashMap<String, LiveObjectId>,
}

struct OpenGuard {
    client: Arc<LiveObjectClient>,
    handle_id: String,
    completed: bool,
}

impl Drop for OpenGuard {
    fn drop(&mut self) {
        if !self.completed {
            self.client.close(&self.handle_id);
        }
    }
}

/// Manages ref-counted local CRDT replicas with one reconnecting `/api/live/{id}/ws` WebSocket per LiveObject.
pub struct LiveObjectClient {
    connector: Arc<dyn LiveConnector>,
    api: Arc<dyn CanopyApi>,
    state: Mutex<LiveClientState>,
    next_tx_id: AtomicU32,
}

impl LiveObjectClient {
    /// Creates a [`LiveObjectClient`] backed by a binary WebSocket connector and the OpenAPI client.
    pub fn new(connector: Arc<dyn LiveConnector>, api: Arc<dyn CanopyApi>) -> Self {
        Self {
            connector,
            api,
            state: Mutex::new(LiveClientState::default()),
            next_tx_id: AtomicU32::new(1),
        }
    }

    /// Opens a ref-counted handle to `object_id`, awaiting initial hydration from the server.
    pub async fn open(
        self: &Arc<Self>,
        object_id: LiveObjectId,
    ) -> Result<(LiveOpenSnapshot, LiveHandleStream), LiveObjectError> {
        self.open_with_handle_id(object_id, None).await
    }

    /// Opens a ref-counted handle to `object_id`, optionally using a caller-assigned `handle_id`.
    pub async fn open_with_handle_id(
        self: &Arc<Self>,
        object_id: LiveObjectId,
        requested_handle_id: Option<String>,
    ) -> Result<(LiveOpenSnapshot, LiveHandleStream), LiveObjectError> {
        let handle_id = requested_handle_id
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| Uuid::new_v4().to_string());

        let (event_tx, event_rx) = mpsc::unbounded();

        let waiter = {
            let mut state = self.state.lock();
            let state = &mut *state;

            if state.handle_to_object.contains_key(&handle_id) {
                return Err(LiveObjectError::Failed(anyhow::anyhow!(
                    "live handle id already in use"
                )));
            }

            let session = state
                .sessions
                .entry(object_id)
                .or_insert_with(LiveDocSession::new);

            session.handles.insert(handle_id.clone(), event_tx);
            state.handle_to_object.insert(handle_id.clone(), object_id);

            if session.hydrated {
                let snap = session.snapshot_for(handle_id, object_id);

                return Ok((snap, LiveHandleStream::new(event_rx)));
            }

            let (waiter_tx, waiter_rx) = oneshot::channel();
            session.open_waiters.push((handle_id.clone(), waiter_tx));

            waiter_rx
        };

        let mut guard = OpenGuard {
            client: Arc::clone(self),
            handle_id,
            completed: false,
        };

        self.ensure_session_running(object_id);

        let snapshot = waiter.await.map_err(|_| {
            LiveObjectError::Failed(anyhow::anyhow!("live session closed before opening"))
        })??;

        guard.completed = true;

        Ok((snapshot, LiveHandleStream::new(event_rx)))
    }

    /// Closes an open handle and releases the underlying socket session if no handles remain.
    pub fn close(&self, handle_id: &str) {
        let mut state = self.state.lock();

        let Some(object_id) = state.handle_to_object.remove(handle_id) else {
            return;
        };

        let remove_session = if let Some(session) = state.sessions.get_mut(&object_id) {
            session.handles.remove(handle_id);
            session.open_waiters.retain(|(id, _)| id != handle_id);

            session.handles.is_empty()
        } else {
            false
        };

        if remove_session
            && let Some(mut session) = state.sessions.remove(&object_id)
            && let Some(loop_handle) = session.active_loop.take()
        {
            loop_handle.abort();
        }
    }

    /// Applies local structured CRDT ops, notifies sibling handles, and queues a binary delta for the server.
    pub fn mutate(
        &self,
        handle_id: &str,
        ops: &[LiveOp],
        undo_group: Option<&str>,
    ) -> Result<(), LiveObjectError> {
        let mut state = self.state.lock();
        let state = &mut *state;

        let object_id = *state
            .handle_to_object
            .get(handle_id)
            .ok_or(LiveObjectError::HandleNotFound)?;

        let Some(session) = state.sessions.get_mut(&object_id) else {
            return Err(LiveObjectError::HandleNotFound);
        };

        if !session.writable {
            return Err(LiveObjectError::ReadOnly);
        }

        let commit = session.doc.apply_local_ops(ops, undo_group)?;

        if !commit.meta.created_tree_nodes.is_empty()
            && let Some(caller_tx) = session.handles.get(handle_id)
        {
            let _ = caller_tx.unbounded_send(LiveHandleEvent::Diff {
                batch: LiveDiffBatch {
                    origin: LiveDiffOrigin::Reconcile,
                    diffs: Vec::new(),
                },
                created_tree_nodes: commit.meta.created_tree_nodes.clone(),
                can_undo: session.doc.can_undo(),
                can_redo: session.doc.can_redo(),
            });
        }

        if !commit.diffs.is_empty() {
            session.broadcast_diffs(commit.diffs, Some(handle_id), HashMap::new());
        }

        if !commit.update_bytes.is_empty() {
            let client_tx_id = self.next_tx_id.fetch_add(1, Ordering::Relaxed);
            let conn_gen = session.connection_gen;

            let sent_gen = if session.sync_state == LiveSyncState::Synced
                && let Some(outbound) = &session.outbound
            {
                let _ = outbound.unbounded_send(LiveClientMessage::Update {
                    client_tx_id,
                    payload: commit.update_bytes.clone(),
                });

                Some(conn_gen)
            } else {
                None
            };

            session.pending_txs.insert(
                client_tx_id,
                PendingTx {
                    payload: commit.update_bytes,
                    sent_gen,
                },
            );

            session.broadcast_state(None);
        }

        Ok(())
    }

    /// Performs local undo on the handle's LiveObject and replicates the resulting CRDT delta.
    pub fn undo(&self, handle_id: &str) -> Result<LiveUndoRedoOutcome, LiveObjectError> {
        self.apply_undo_redo(handle_id, true)
    }

    /// Performs local redo on the handle's LiveObject and replicates the resulting CRDT delta.
    pub fn redo(&self, handle_id: &str) -> Result<LiveUndoRedoOutcome, LiveObjectError> {
        self.apply_undo_redo(handle_id, false)
    }

    fn apply_undo_redo(
        &self,
        handle_id: &str,
        is_undo: bool,
    ) -> Result<LiveUndoRedoOutcome, LiveObjectError> {
        let mut state = self.state.lock();
        let state = &mut *state;

        let object_id = *state
            .handle_to_object
            .get(handle_id)
            .ok_or(LiveObjectError::HandleNotFound)?;

        let Some(session) = state.sessions.get_mut(&object_id) else {
            return Err(LiveObjectError::HandleNotFound);
        };

        if !session.writable {
            return Err(LiveObjectError::ReadOnly);
        }

        let outcome = if is_undo {
            session.doc.undo()
        } else {
            session.doc.redo()
        }?;

        let applied = if let Some((update_bytes, diffs)) = outcome {
            session.broadcast_diffs(diffs, None, HashMap::new());

            let client_tx_id = self.next_tx_id.fetch_add(1, Ordering::Relaxed);
            let conn_gen = session.connection_gen;

            let sent_gen = if session.sync_state == LiveSyncState::Synced
                && let Some(outbound) = &session.outbound
            {
                let _ = outbound.unbounded_send(LiveClientMessage::Update {
                    client_tx_id,
                    payload: update_bytes.clone(),
                });

                Some(conn_gen)
            } else {
                None
            };

            session.pending_txs.insert(
                client_tx_id,
                PendingTx {
                    payload: update_bytes,
                    sent_gen,
                },
            );

            session.broadcast_state(None);

            true
        } else {
            false
        };

        Ok(LiveUndoRedoOutcome {
            applied,
            can_undo: session.doc.can_undo(),
            can_redo: session.doc.can_redo(),
        })
    }

    /// Sends a JSON presence update (or empty deletion when `value` is null) to the server.
    pub fn set_presence(&self, handle_id: &str, value: &Value) -> Result<(), LiveObjectError> {
        let state = self.state.lock();

        let object_id = *state
            .handle_to_object
            .get(handle_id)
            .ok_or(LiveObjectError::HandleNotFound)?;

        let Some(session) = state.sessions.get(&object_id) else {
            return Err(LiveObjectError::HandleNotFound);
        };

        let payload = if value.is_null() {
            Vec::new()
        } else {
            serde_json::to_vec(value).map_err(|err| LiveObjectError::Failed(err.into()))?
        };

        if let Some(outbound) = &session.outbound {
            let _ = outbound.unbounded_send(LiveClientMessage::Presence { payload });
        }

        Ok(())
    }

    /// Stops all active session reconnect loops and clears client state.
    pub fn stop(&self) {
        let mut state = self.state.lock();

        for (_, mut session) in state.sessions.drain() {
            if let Some(handle) = session.active_loop.take() {
                handle.abort();
            }
        }

        state.handle_to_object.clear();
    }

    fn ensure_session_running(self: &Arc<Self>, object_id: LiveObjectId) {
        let mut state = self.state.lock();

        let Some(session) = state.sessions.get_mut(&object_id) else {
            return;
        };

        if session.active_loop.is_some() {
            return;
        }

        let connector = Arc::clone(&self.connector);

        #[cfg(not(target_arch = "wasm32"))]
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };

        let (abort, abort_reg) = AbortHandle::new_pair();
        session.active_loop = Some(abort);
        drop(state);

        let client = Arc::clone(self);

        let task = async move {
            let loop_fut = async move {
                loop {
                    let backoff = ExponentialBuilder::default()
                        .with_min_delay(INITIAL_RECONNECT_DELAY)
                        .with_max_delay(MAX_RECONNECT_DELAY)
                        .without_max_times();

                    let stream = match (|| connector.connect(object_id))
                        .retry(backoff)
                        .when(|err| !matches!(err, super::LiveStreamError::Unauthorized))
                        .await
                    {
                        Ok(stream) => stream,
                        Err(super::LiveStreamError::Unauthorized) => {
                            client.fail_synced(object_id, LiveObjectError::Unauthorized);
                            break;
                        }
                        Err(_) => continue,
                    };

                    let should_reconnect = client.run_connected_stream(object_id, stream).await;

                    if !should_reconnect {
                        break;
                    }

                    client.mark_session_offline(object_id);

                    DefaultSleeper::default()
                        .sleep(INITIAL_RECONNECT_DELAY)
                        .await;
                }
            };

            let _ = Abortable::new(loop_fut, abort_reg).await;
        };

        #[cfg(not(target_arch = "wasm32"))]
        runtime.spawn(task);

        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(task);
    }

    fn mark_session_offline(&self, object_id: LiveObjectId) {
        let mut state = self.state.lock();

        let Some(session) = state.sessions.get_mut(&object_id) else {
            return;
        };

        session.outbound = None;
        session.fetching_snapshot = false;
        session.buffered_updates.clear();

        if session.sync_state != LiveSyncState::Closed {
            session.sync_state = LiveSyncState::Offline;
            session.broadcast_state(None);
        }
    }

    fn sweep_expired_presence(&self, object_id: LiveObjectId) {
        let state = self.state.lock();

        if let Some(session) = state.sessions.get(&object_id)
            && session.presence.remove_outdated()
        {
            session.broadcast_presence();
        }
    }

    async fn run_connected_stream(
        self: &Arc<Self>,
        object_id: LiveObjectId,
        stream: super::BoxLiveStream,
    ) -> bool {
        let (outbound_tx, mut outbound_rx) = mpsc::unbounded();

        let Some((conn_gen, initial_sync)) = ({
            let mut state = self.state.lock();

            state.sessions.get_mut(&object_id).map(|session| {
                session.connection_gen = session.connection_gen.saturating_add(1);
                session.outbound = Some(outbound_tx);

                let sync = LiveClientMessage::Sync {
                    version_vector: session.doc.encode_version_vector(),
                };

                (session.connection_gen, sync)
            })
        }) else {
            return false;
        };

        let (mut sink, mut rx) = stream.split();

        if sink.send(initial_sync).await.is_err() {
            return true;
        }

        let send_fut = async {
            while let Some(msg) = outbound_rx.next().await {
                if sink.send(msg).await.is_err() {
                    break;
                }
            }
        };

        let recv_fut = async {
            let mut should_reconnect = true;

            while let Some(Ok(message)) = rx.next().await {
                if !self.handle_server_message(object_id, conn_gen, message) {
                    should_reconnect = false;

                    break;
                }
            }

            should_reconnect
        };

        let sweep_fut = async {
            loop {
                DefaultSleeper::default()
                    .sleep(PRESENCE_SWEEP_INTERVAL)
                    .await;
                self.sweep_expired_presence(object_id);
            }
        };

        let send_fut = pin!(send_fut);
        let recv_fut = pin!(recv_fut);
        let io_fut = select(send_fut, recv_fut);
        let sweep_fut = pin!(sweep_fut);

        match select(io_fut, sweep_fut).await {
            Either::Left((Either::Right((should_reconnect, _)), _)) => should_reconnect,
            Either::Left((Either::Left(_), _)) | Either::Right(_) => true,
        }
    }

    fn handle_server_message(
        self: &Arc<Self>,
        object_id: LiveObjectId,
        conn_gen: u64,
        message: LiveServerMessage,
    ) -> bool {
        match message {
            LiveServerMessage::Synced {
                writable,
                seq,
                sync,
                presence,
            } => match sync {
                LiveOpenSync::Inline { bytes, reset } => {
                    self.finish_synced(object_id, conn_gen, writable, seq, bytes, reset, presence);
                }
                LiveOpenSync::FetchHttp {
                    snapshot_seq,
                    reset,
                } => {
                    let api = Arc::clone(&self.api);

                    {
                        let mut state = self.state.lock();

                        let Some(session) = state.sessions.get_mut(&object_id) else {
                            return false;
                        };

                        session.fetching_snapshot = true;
                        session.buffered_updates.clear();
                    }

                    let client = Arc::clone(self);
                    let base_seq = seq.max(snapshot_seq);

                    let fetch_task = async move {
                        match fetch_snapshot(api.as_ref(), object_id).await {
                            Ok((fetched_seq, bytes)) => {
                                client.finish_synced(
                                    object_id,
                                    conn_gen,
                                    writable,
                                    base_seq.max(fetched_seq),
                                    bytes,
                                    reset,
                                    presence,
                                );
                            }
                            Err(err) => {
                                client.fail_synced(object_id, err);
                            }
                        }
                    };

                    #[cfg(not(target_arch = "wasm32"))]
                    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                        runtime.spawn(fetch_task);
                    }

                    #[cfg(target_arch = "wasm32")]
                    wasm_bindgen_futures::spawn_local(fetch_task);
                }
            },

            LiveServerMessage::Update { seq, payload, .. } => {
                let mut state = self.state.lock();

                let Some(session) = state.sessions.get_mut(&object_id) else {
                    return false;
                };

                if session.fetching_snapshot {
                    session.buffered_updates.push((seq, payload));

                    return true;
                }

                session.seq = session.seq.max(seq);

                if let Ok(diffs) = session.doc.import_remote(&payload)
                    && !diffs.is_empty()
                {
                    session.broadcast_diffs(diffs, None, HashMap::new());
                }
            }

            LiveServerMessage::Ack { client_tx_id, seq } => {
                let mut state = self.state.lock();

                let Some(session) = state.sessions.get_mut(&object_id) else {
                    return false;
                };

                session.seq = session.seq.max(seq);
                session.pending_txs.remove(&client_tx_id);
                session.broadcast_state(None);
            }

            LiveServerMessage::Presence { payload, .. } => {
                let state = self.state.lock();

                let Some(session) = state.sessions.get(&object_id) else {
                    return false;
                };

                if session.presence.apply(&payload).is_ok() {
                    session.broadcast_presence();
                }
            }

            LiveServerMessage::AccessUpdated { writable } => {
                let mut state = self.state.lock();

                let Some(session) = state.sessions.get_mut(&object_id) else {
                    return false;
                };

                session.writable = writable;
                session.broadcast_state(None);
            }

            LiveServerMessage::Closed { reason } => {
                let mut state = self.state.lock();

                let Some(session) = state.sessions.get_mut(&object_id) else {
                    return false;
                };

                let terminal = matches!(
                    reason,
                    LiveCloseReason::AccessRevoked | LiveCloseReason::Deleted
                );

                if terminal {
                    let msg = format!("live object closed: {reason:?}");
                    session.sync_state = LiveSyncState::Closed;
                    session.writable = false;
                    session.fetching_snapshot = false;
                    session.buffered_updates.clear();
                    session.outbound = None;

                    for (_, waiter) in session.open_waiters.drain(..) {
                        let _ =
                            waiter.send(Err(LiveObjectError::Failed(anyhow::anyhow!(msg.clone()))));
                    }

                    session.broadcast_state(Some(msg));

                    return false;
                }

                return true;
            }

            LiveServerMessage::Error {
                client_tx_id,
                code,
                message,
            } => {
                let mut state = self.state.lock();

                let Some(session) = state.sessions.get_mut(&object_id) else {
                    return false;
                };

                if let Some(tx_id) = client_tx_id {
                    session.pending_txs.remove(&tx_id);
                }

                if code == LiveErrorCode::ReadOnly {
                    session.writable = false;
                }

                let mut terminal = false;

                if !session.hydrated {
                    session.sync_state = LiveSyncState::Error;
                    session.fetching_snapshot = false;
                    session.outbound = None;

                    terminal = matches!(
                        code,
                        LiveErrorCode::Unauthorized
                            | LiveErrorCode::Forbidden
                            | LiveErrorCode::NotFound
                            | LiveErrorCode::InvalidUpdate
                    );

                    for (_, waiter) in session.open_waiters.drain(..) {
                        let err = match code {
                            LiveErrorCode::Unauthorized => LiveObjectError::Unauthorized,
                            LiveErrorCode::ReadOnly => LiveObjectError::ReadOnly,
                            _ => LiveObjectError::Failed(anyhow::anyhow!(message.clone())),
                        };

                        let _ = waiter.send(Err(err));
                    }
                }

                session.broadcast_state(Some(message));

                return !terminal;
            }
        }

        true
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_synced(
        &self,
        object_id: LiveObjectId,
        conn_gen: u64,
        writable: bool,
        seq: u64,
        bytes: Vec<u8>,
        reset: bool,
        presence: Vec<u8>,
    ) {
        let mut state = self.state.lock();

        let Some(session) = state.sessions.get_mut(&object_id) else {
            return;
        };

        if session.connection_gen != conn_gen {
            return;
        }

        session.fetching_snapshot = false;

        let was_hydrated = session.hydrated;
        let buffered = std::mem::take(&mut session.buffered_updates);
        let mut diffs = Vec::new();
        let mut emit_reset = false;

        if !bytes.is_empty() {
            if was_hydrated && reset {
                let mut fresh = LiveDoc::new();

                if let Err(error) = fresh.hydrate(&bytes) {
                    let msg = error.to_string();
                    session.sync_state = LiveSyncState::Error;
                    session.broadcast_state(Some(msg));

                    return;
                }

                for pending in session.pending_txs.values() {
                    let _ = fresh.hydrate(&pending.payload);
                }

                session.doc = fresh;
                emit_reset = true;
            } else if was_hydrated {
                if let Ok(incoming_diffs) = session.doc.import_remote(&bytes) {
                    diffs = incoming_diffs;
                }
            } else if let Err(error) = session.doc.hydrate(&bytes) {
                let msg = error.to_string();
                session.sync_state = LiveSyncState::Error;

                for (_, waiter) in session.open_waiters.drain(..) {
                    let _ = waiter.send(Err(LiveObjectError::Failed(anyhow::anyhow!(msg.clone()))));
                }

                session.broadcast_state(Some(msg));

                return;
            }
        }

        session.seq = session.seq.max(seq);

        for (upd_seq, payload) in buffered {
            session.seq = session.seq.max(upd_seq);

            if let Ok(mut incoming) = session.doc.import_remote(&payload)
                && !emit_reset
                && was_hydrated
            {
                diffs.append(&mut incoming);
            }
        }

        if !presence.is_empty() {
            let _ = session.presence.apply(&presence);
        }

        session.writable = writable;
        session.sync_state = LiveSyncState::Synced;
        session.hydrated = true;

        let waiters = std::mem::take(&mut session.open_waiters);

        for (handle_id, waiter) in waiters {
            let snap = session.snapshot_for(handle_id, object_id);
            let _ = waiter.send(Ok(snap));
        }

        if emit_reset {
            session.broadcast_reset();
        } else if !diffs.is_empty() {
            session.broadcast_diffs(diffs, None, HashMap::new());
        }

        session.broadcast_presence();
        session.broadcast_state(None);

        if let Some(outbound) = &session.outbound {
            for (&client_tx_id, pending) in &mut session.pending_txs {
                if pending.sent_gen == Some(conn_gen) {
                    continue;
                }

                pending.sent_gen = Some(conn_gen);

                let _ = outbound.unbounded_send(LiveClientMessage::Update {
                    client_tx_id,
                    payload: pending.payload.clone(),
                });
            }
        }
    }

    fn fail_synced(&self, object_id: LiveObjectId, error: LiveObjectError) {
        let mut state = self.state.lock();

        let Some(session) = state.sessions.get_mut(&object_id) else {
            return;
        };

        let message = error.to_string();
        let unauthorized = matches!(error, LiveObjectError::Unauthorized);

        session.fetching_snapshot = false;
        session.buffered_updates.clear();
        session.sync_state = LiveSyncState::Error;

        for (_, waiter) in session.open_waiters.drain(..) {
            let err = if unauthorized {
                LiveObjectError::Unauthorized
            } else {
                LiveObjectError::Failed(anyhow::anyhow!(message.clone()))
            };

            let _ = waiter.send(Err(err));
        }

        session.broadcast_state(Some(message));
    }
}

async fn fetch_snapshot(
    api: &dyn CanopyApi,
    object_id: LiveObjectId,
) -> Result<(u64, Vec<u8>), LiveObjectError> {
    let id: Uuid = object_id.into();

    let response = api.get_live_snapshot(&id).await.map_err(|error| {
        let is_unauthorized = matches!(
            &error,
            canopy_api_client::Error::ErrorResponse(resp)
                if resp.status() == reqwest::StatusCode::UNAUTHORIZED
        ) || matches!(
            &error,
            canopy_api_client::Error::Custom(message) if message.starts_with(AUTH_ERROR_PREFIX)
        );

        if is_unauthorized {
            LiveObjectError::Unauthorized
        } else {
            LiveObjectError::Failed(anyhow::anyhow!("{error}"))
        }
    })?;

    let seq = response
        .headers()
        .get("x-canopy-live-seq")
        .and_then(|val| val.to_str().ok())
        .and_then(|raw| raw.parse::<u64>().ok())
        .unwrap_or(0);

    let mut stream = response.into_inner_stream();
    let mut bytes = Vec::new();

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|err| LiveObjectError::Failed(anyhow::anyhow!("{err}")))?;
        bytes.extend_from_slice(&chunk);
    }

    Ok((seq, bytes))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use canopy_api_client::{ByteStream, MockCanopyApi, ResponseValue};
    use canopy_live_crdt::{
        ContainerAddress, ContainerKind, LiveDiffKind, LiveDoc, LiveOp, LiveValue,
    };
    use canopy_protocol::{
        LiveClientMessage, LiveCloseReason, LiveErrorCode, LiveObjectId, LiveOpenSync,
        LiveServerMessage, UserId,
    };
    use futures::{Sink, Stream, StreamExt, channel::mpsc};
    use reqwest::{
        StatusCode,
        header::{HeaderMap, HeaderValue},
    };
    use serde_json::json;
    use uuid::Uuid;

    use super::*;
    use crate::services::live::{BoxLiveStream, LiveStreamError, MockLiveConnector};

    struct ChannelStream {
        tx: mpsc::UnboundedSender<LiveClientMessage>,
        rx: mpsc::UnboundedReceiver<Result<LiveServerMessage, LiveStreamError>>,
    }

    impl Stream for ChannelStream {
        type Item = Result<LiveServerMessage, LiveStreamError>;

        fn poll_next(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Self::Item>> {
            std::pin::Pin::new(&mut self.rx).poll_next(cx)
        }
    }

    impl Sink<LiveClientMessage> for ChannelStream {
        type Error = LiveStreamError;

        fn poll_ready(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), Self::Error>> {
            std::task::Poll::Ready(Ok(()))
        }

        fn start_send(
            self: std::pin::Pin<&mut Self>,
            item: LiveClientMessage,
        ) -> Result<(), Self::Error> {
            self.tx
                .unbounded_send(item)
                .map_err(|_| LiveStreamError::Transport(anyhow::anyhow!("closed")))
        }

        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), Self::Error>> {
            std::task::Poll::Ready(Ok(()))
        }

        fn poll_close(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), Self::Error>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn live_client_open_mutate_sibling_diff_undo_and_remote_import() {
        let object_id = LiveObjectId::from(Uuid::from_u128(10));
        let (client_tx, mut server_rx) = mpsc::unbounded::<LiveClientMessage>();
        let (server_tx, client_rx) =
            mpsc::unbounded::<Result<LiveServerMessage, LiveStreamError>>();

        let stream_holder = Arc::new(Mutex::new(Some(Box::pin(ChannelStream {
            tx: client_tx,
            rx: client_rx,
        }) as BoxLiveStream)));

        let mut connector = MockLiveConnector::new();

        connector.expect_connect().returning(move |id| {
            assert_eq!(id, object_id);

            stream_holder
                .lock()
                .take()
                .ok_or_else(|| LiveStreamError::Transport(anyhow::anyhow!("reconnect exhausted")))
        });

        let client = Arc::new(LiveObjectClient::new(
            Arc::new(connector),
            Arc::new(MockCanopyApi::new()),
        ));

        let mut seed_doc = LiveDoc::with_peer_id(1).unwrap();

        let seed = seed_doc
            .apply_local_ops(
                &[LiveOp::MapSet {
                    target: ContainerAddress::root("meta", ContainerKind::Map),
                    key: "title".into(),
                    value: "Initial".into(),
                }],
                None,
            )
            .unwrap();

        let server_tx_open = server_tx.clone();

        tokio::spawn(async move {
            let Some(LiveClientMessage::Sync { .. }) = server_rx.next().await else {
                panic!("expected Sync");
            };

            server_tx_open
                .unbounded_send(Ok(LiveServerMessage::Synced {
                    writable: true,
                    seq: 1,
                    sync: LiveOpenSync::Inline {
                        bytes: seed.update_bytes,
                        reset: true,
                    },
                    presence: Vec::new(),
                }))
                .unwrap();

            let mut next_seq = 2u64;

            while let Some(msg) = server_rx.next().await {
                if let LiveClientMessage::Update { client_tx_id, .. } = msg {
                    let _ = server_tx_open.unbounded_send(Ok(LiveServerMessage::Ack {
                        client_tx_id,
                        seq: next_seq,
                    }));

                    next_seq += 1;
                }
            }
        });

        let (snap_a, mut stream_a) = client
            .open_with_handle_id(object_id, Some("custom-handle-a".into()))
            .await
            .unwrap();

        assert_eq!(snap_a.handle_id, "custom-handle-a");
        assert!(snap_a.writable);
        assert!(!snap_a.pending_writes);
        assert_eq!(snap_a.snapshot["meta"]["title"], json!("Initial"));

        let (snap_b, mut stream_b) = client.open(object_id).await.unwrap();
        assert_ne!(snap_a.handle_id, snap_b.handle_id);

        client
            .mutate(
                &snap_a.handle_id,
                &[LiveOp::MapSet {
                    target: ContainerAddress::root("meta", ContainerKind::Map),
                    key: "title".into(),
                    value: "Edited".into(),
                }],
                None,
            )
            .unwrap();

        let sibling_event = loop {
            match stream_b.next().await.unwrap() {
                LiveHandleEvent::Diff { batch, .. } => break batch,
                _ => continue,
            }
        };

        assert_eq!(sibling_event.diffs.len(), 1);

        match &sibling_event.diffs[0].diff {
            LiveDiffKind::Map { updated, deleted } => {
                assert_eq!(updated.get("title"), Some(&LiveValue::from("Edited")));
                assert!(deleted.is_empty());
            }
            other => panic!("expected map diff, got {other:?}"),
        }

        let undone = client.undo(&snap_a.handle_id).unwrap();
        assert!(undone.applied);
        assert!(undone.can_redo);

        let mut remote_doc = LiveDoc::with_peer_id(99).unwrap();

        let remote_commit = remote_doc
            .apply_local_ops(
                &[LiveOp::MapSet {
                    target: ContainerAddress::root("meta", ContainerKind::Map),
                    key: "subtitle".into(),
                    value: "From Peer".into(),
                }],
                None,
            )
            .unwrap();

        server_tx
            .unbounded_send(Ok(LiveServerMessage::Update {
                seq: 10,
                author_id: UserId::from(Uuid::from_u128(42)),
                payload: remote_commit.update_bytes,
            }))
            .unwrap();

        let remote_diff = loop {
            match stream_a.next().await.unwrap() {
                LiveHandleEvent::Diff { batch, .. } if batch.origin == LiveDiffOrigin::Remote => {
                    break batch;
                }
                _ => continue,
            }
        };

        assert_eq!(remote_diff.diffs.len(), 1);

        client.close(&snap_a.handle_id);
        client.close(&snap_b.handle_id);
        client.stop();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn fetch_http_buffers_concurrent_updates_and_emits_reset_on_shallow_reconnect() {
        let object_id = LiveObjectId::from(Uuid::from_u128(20));
        let (client_tx, mut server_rx) = mpsc::unbounded::<LiveClientMessage>();
        let (server_tx, client_rx) =
            mpsc::unbounded::<Result<LiveServerMessage, LiveStreamError>>();

        let stream_holder = Arc::new(Mutex::new(Some(Box::pin(ChannelStream {
            tx: client_tx,
            rx: client_rx,
        }) as BoxLiveStream)));

        let mut connector = MockLiveConnector::new();

        connector.expect_connect().returning(move |id| {
            assert_eq!(id, object_id);

            stream_holder
                .lock()
                .take()
                .ok_or_else(|| LiveStreamError::Transport(anyhow::anyhow!("done")))
        });

        let mut seed_doc = LiveDoc::with_peer_id(1).unwrap();

        seed_doc
            .apply_local_ops(
                &[LiveOp::MapSet {
                    target: ContainerAddress::root("meta", ContainerKind::Map),
                    key: "title".into(),
                    value: "From HTTP".into(),
                }],
                None,
            )
            .unwrap();

        let snap_bytes = seed_doc.export_snapshot().unwrap();
        let (fetch_gate_tx, fetch_gate_rx) = oneshot::channel::<()>();
        let gate = Arc::new(Mutex::new(Some(fetch_gate_rx)));

        let mut api = MockCanopyApi::new();
        let expected_id: Uuid = object_id.into();

        api.expect_get_live_snapshot()
            .once()
            .withf(move |id| *id == expected_id)
            .returning(move |_| {
                let bytes = snap_bytes.clone();
                let rx = gate.lock().take().unwrap();
                let _ = futures::executor::block_on(rx);

                let mut headers = HeaderMap::new();
                headers.insert("x-canopy-live-seq", HeaderValue::from_static("5"));

                let stream =
                    ByteStream::new(Box::pin(futures::stream::once(
                        async move { Ok(bytes.into()) },
                    )));

                Ok(ResponseValue::new(stream, StatusCode::OK, headers))
            });

        let client = Arc::new(LiveObjectClient::new(Arc::new(connector), Arc::new(api)));

        let mut concurrent_doc = LiveDoc::with_peer_id(2).unwrap();

        let concurrent_update = concurrent_doc
            .apply_local_ops(
                &[LiveOp::MapSet {
                    target: ContainerAddress::root("meta", ContainerKind::Map),
                    key: "extra".into(),
                    value: "Buffered".into(),
                }],
                None,
            )
            .unwrap()
            .update_bytes;

        let server_tx_task = server_tx.clone();

        tokio::spawn(async move {
            let Some(LiveClientMessage::Sync { .. }) = server_rx.next().await else {
                panic!("expected Sync");
            };

            server_tx_task
                .unbounded_send(Ok(LiveServerMessage::Synced {
                    writable: true,
                    seq: 5,
                    sync: LiveOpenSync::FetchHttp {
                        snapshot_seq: 5,
                        reset: true,
                    },
                    presence: Vec::new(),
                }))
                .unwrap();

            // Send an Update while HTTP download is still in flight.
            server_tx_task
                .unbounded_send(Ok(LiveServerMessage::Update {
                    seq: 6,
                    author_id: UserId::from(Uuid::from_u128(3)),
                    payload: concurrent_update,
                }))
                .unwrap();

            tokio::time::sleep(Duration::from_millis(25)).await;
            let _ = fetch_gate_tx.send(());
        });

        let (snap, mut stream) = client.open(object_id).await.unwrap();

        assert_eq!(snap.seq, 6);
        assert_eq!(snap.snapshot["meta"]["title"], json!("From HTTP"));
        assert_eq!(snap.snapshot["meta"]["extra"], json!("Buffered"));

        // AccessUpdated updates writable state; Closed moves to Closed.
        server_tx
            .unbounded_send(Ok(LiveServerMessage::AccessUpdated { writable: false }))
            .unwrap();

        let became_ro = loop {
            match stream.next().await.unwrap() {
                LiveHandleEvent::State {
                    writable: false, ..
                } => break true,
                _ => continue,
            }
        };

        assert!(became_ro);

        server_tx
            .unbounded_send(Ok(LiveServerMessage::Closed {
                reason: LiveCloseReason::Deleted,
            }))
            .unwrap();

        let closed = loop {
            match stream.next().await.unwrap() {
                LiveHandleEvent::State {
                    state: LiveSyncState::Closed,
                    ..
                } => break true,
                _ => continue,
            }
        };

        assert!(closed);
        client.stop();
    }

    #[tokio::test]
    async fn readonly_error_clears_pending_writes() {
        let object_id = LiveObjectId::from(Uuid::from_u128(30));
        let (client_tx, mut server_rx) = mpsc::unbounded::<LiveClientMessage>();
        let (server_tx, client_rx) =
            mpsc::unbounded::<Result<LiveServerMessage, LiveStreamError>>();

        let stream_holder = Arc::new(Mutex::new(Some(Box::pin(ChannelStream {
            tx: client_tx,
            rx: client_rx,
        }) as BoxLiveStream)));

        let mut connector = MockLiveConnector::new();

        connector.expect_connect().returning(move |id| {
            assert_eq!(id, object_id);

            stream_holder
                .lock()
                .take()
                .ok_or_else(|| LiveStreamError::Transport(anyhow::anyhow!("done")))
        });

        let client = Arc::new(LiveObjectClient::new(
            Arc::new(connector),
            Arc::new(MockCanopyApi::new()),
        ));

        let server_tx_task = server_tx.clone();

        tokio::spawn(async move {
            let Some(LiveClientMessage::Sync { .. }) = server_rx.next().await else {
                return;
            };

            server_tx_task
                .unbounded_send(Ok(LiveServerMessage::Synced {
                    writable: true,
                    seq: 0,
                    sync: LiveOpenSync::Inline {
                        bytes: Vec::new(),
                        reset: true,
                    },
                    presence: Vec::new(),
                }))
                .unwrap();

            if let Some(LiveClientMessage::Update { client_tx_id, .. }) = server_rx.next().await {
                server_tx_task
                    .unbounded_send(Ok(LiveServerMessage::Error {
                        client_tx_id: Some(client_tx_id),
                        code: LiveErrorCode::ReadOnly,
                        message: "read-only".into(),
                    }))
                    .unwrap();
            }
        });

        let (snap, mut stream) = client.open(object_id).await.unwrap();

        client
            .mutate(
                &snap.handle_id,
                &[LiveOp::MapSet {
                    target: ContainerAddress::root("meta", ContainerKind::Map),
                    key: "x".into(),
                    value: 1.into(),
                }],
                None,
            )
            .unwrap();

        let cleared = loop {
            match stream.next().await.unwrap() {
                LiveHandleEvent::State {
                    writable: false,
                    pending_writes: false,
                    error: Some(_),
                    ..
                } => break true,
                _ => continue,
            }
        };

        assert!(cleared);
        client.stop();
    }

    #[tokio::test]
    async fn open_fails_promptly_on_unauthorized_stream() {
        let object_id = LiveObjectId::from(Uuid::from_u128(31));
        let mut connector = MockLiveConnector::new();

        connector.expect_connect().times(1).returning(move |id| {
            assert_eq!(id, object_id);
            Err(LiveStreamError::Unauthorized)
        });

        let client = Arc::new(LiveObjectClient::new(
            Arc::new(connector),
            Arc::new(MockCanopyApi::new()),
        ));

        let err = client.open(object_id).await.unwrap_err();

        assert!(matches!(err, LiveObjectError::Unauthorized));
        client.stop();
    }
}
