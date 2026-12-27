//! Real-time LiveObject synchronization service, in-memory document hub, and WebSocket session orchestration.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use async_trait::async_trait;
use canopy_live_crdt::{LiveCrdtError, LiveDoc, LiveEphemeralStore};
use canopy_protocol::{
    ApiScope, LiveClientMessage, LiveCloseReason, LiveErrorCode, LiveObjectId, LiveOpenSync,
    LiveServerMessage, TenantId, UserId,
};
use canopy_server_event_bus::{
    LiveObjectBus, LiveObjectBusError, LiveObjectBusMessage, LiveObjectChannel,
    LiveObjectControlEvent,
};
use canopy_server_repositories::{
    live_object::{
        LiveObjectRecord, LiveObjectRepository, LiveObjectRepositoryError, LiveObjectState,
    },
    task::TaskRepository,
};
use chrono::Utc;
use futures::StreamExt;
use tokio::sync::{Mutex, Notify};
use uuid::Uuid;

use crate::{
    authn::AuthenticatedPrincipal,
    authz::{AccessRequirement, AuthorizationError, AuthorizationService},
    tasks::into_new_task,
};

pub mod tasks;

#[cfg(test)]
mod tests;

pub use tasks::{
    CompactLiveObjectHandler, CompactLiveObjectTask, LiveObjectEffectHandler, LiveObjectEffectTask,
};

pub(crate) const DEFAULT_MAX_UPDATE_BYTES: usize = 256 * 1024;
const DEFAULT_MAX_PRESENCE_BYTES: usize = 16 * 1024;
pub(crate) const DEFAULT_MAX_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;
const DEFAULT_INLINE_SNAPSHOT_LIMIT_BYTES: usize = 512 * 1024;
const DEFAULT_COMPACTION_UPDATE_THRESHOLD: u64 = 200;
const DEFAULT_COMPACTION_BYTES_THRESHOLD: u64 = 512 * 1024;
const DEFAULT_MAX_UPDATES_PER_SECOND: u32 = 60;
const DEFAULT_MAX_PRESENCE_PER_SECOND: u32 = 60;
const MAX_APPEND_CONFLICT_RETRIES: u8 = 3;

/// Configuration limits for [`LiveObjectService`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LiveObjectServiceConfig {
    pub max_update_bytes: usize,
    pub max_presence_bytes: usize,
    pub max_document_bytes: usize,
    pub inline_snapshot_limit_bytes: usize,
    pub compaction_update_threshold: u64,
    pub compaction_bytes_threshold: u64,
    pub max_updates_per_second: u32,
    pub max_presence_per_second: u32,
}

impl Default for LiveObjectServiceConfig {
    fn default() -> Self {
        Self {
            max_update_bytes: DEFAULT_MAX_UPDATE_BYTES,
            max_presence_bytes: DEFAULT_MAX_PRESENCE_BYTES,
            max_document_bytes: DEFAULT_MAX_DOCUMENT_BYTES,
            inline_snapshot_limit_bytes: DEFAULT_INLINE_SNAPSHOT_LIMIT_BYTES,
            compaction_update_threshold: DEFAULT_COMPACTION_UPDATE_THRESHOLD,
            compaction_bytes_threshold: DEFAULT_COMPACTION_BYTES_THRESHOLD,
            max_updates_per_second: DEFAULT_MAX_UPDATES_PER_SECOND,
            max_presence_per_second: DEFAULT_MAX_PRESENCE_PER_SECOND,
        }
    }
}

/// Errors returned by HTTP/RPC LiveObject service methods.
#[derive(Debug, thiserror::Error)]
pub enum LiveObjectServiceError {
    #[error("live object not found")]
    NotFound,
    #[error("access denied")]
    Forbidden,
    #[error("invalid live object payload: {0}")]
    InvalidPayload(#[source] anyhow::Error),
    #[error("internal live object error: {0}")]
    Internal(#[source] anyhow::Error),
}

impl From<LiveObjectRepositoryError> for LiveObjectServiceError {
    fn from(error: LiveObjectRepositoryError) -> Self {
        match error {
            LiveObjectRepositoryError::NotFound => Self::NotFound,
            LiveObjectRepositoryError::InvalidRequest(error) => Self::InvalidPayload(error),
            other => Self::Internal(other.into()),
        }
    }
}

impl From<LiveCrdtError> for LiveObjectServiceError {
    fn from(error: LiveCrdtError) -> Self {
        Self::InvalidPayload(error.into())
    }
}

impl From<LiveObjectBusError> for LiveObjectServiceError {
    fn from(error: LiveObjectBusError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<AuthorizationError> for LiveObjectServiceError {
    fn from(error: AuthorizationError) -> Self {
        match error {
            AuthorizationError::Forbidden | AuthorizationError::InsufficientScope(_) => {
                Self::Forbidden
            }
            AuthorizationError::Internal(error) => Self::Internal(error),
        }
    }
}

/// Transport error on a bidirectional `/api/live/{id}/ws` session.
#[derive(Debug, thiserror::Error)]
pub enum LiveTransportError {
    #[error("transport closed")]
    Closed,
    #[error("transport failure: {0}")]
    Io(#[source] anyhow::Error),
}

/// Bidirectional binary message transport for `/api/live/{id}/ws`.
#[async_trait]
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
pub trait LiveTransport: Send {
    async fn send(&mut self, message: LiveServerMessage) -> Result<(), LiveTransportError>;

    async fn recv(&mut self) -> Option<Result<LiveClientMessage, LiveTransportError>>;

    async fn close(&mut self) {}
}

/// Hydrates a [`LiveDoc`] from a persisted snapshot and ordered tail updates.
pub(crate) fn hydrate_live_doc(state: &LiveObjectState) -> Result<LiveDoc, LiveCrdtError> {
    let mut doc = LiveDoc::new();

    if let Some(snapshot) = &state.snapshot {
        doc.hydrate(&snapshot.snapshot_bytes)?;
    }

    for update in &state.updates {
        doc.hydrate(&update.update_bytes)?;
    }

    Ok(doc)
}

struct CachedDoc {
    doc: LiveDoc,
    presence: LiveEphemeralStore,
    latest_seq: u64,
    contiguous_seq: u64,
    snapshot_seq: u64,
    byte_size: u64,
}

struct HubEntry {
    subscribers: usize,
    doc: Arc<Mutex<CachedDoc>>,
}

#[derive(Default)]
struct LiveDocHub {
    docs: StdMutex<HashMap<(TenantId, LiveObjectId), HubEntry>>,
}

struct HubLease {
    hub: Arc<LiveDocHub>,
    tenant_id: TenantId,
    object_id: LiveObjectId,
    doc: Arc<Mutex<CachedDoc>>,
}

impl Drop for HubLease {
    fn drop(&mut self) {
        let mut docs = self
            .hub
            .docs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let remove = match docs.get_mut(&(self.tenant_id, self.object_id)) {
            Some(entry) if Arc::ptr_eq(&entry.doc, &self.doc) => {
                entry.subscribers = entry.subscribers.saturating_sub(1);

                entry.subscribers == 0
            }
            _ => false,
        };

        if remove {
            docs.remove(&(self.tenant_id, self.object_id));
        }
    }
}

impl LiveDocHub {
    fn get_cached(&self, tenant_id: TenantId, id: LiveObjectId) -> Option<Arc<Mutex<CachedDoc>>> {
        self.docs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&(tenant_id, id))
            .map(|entry| Arc::clone(&entry.doc))
    }

    fn evict(&self, tenant_id: TenantId, id: LiveObjectId) {
        self.docs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&(tenant_id, id));
    }

    fn try_lease(self: &Arc<Self>, tenant_id: TenantId, id: LiveObjectId) -> Option<HubLease> {
        let mut docs = self
            .docs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let entry = docs.get_mut(&(tenant_id, id))?;
        entry.subscribers += 1;

        Some(HubLease {
            hub: Arc::clone(self),
            tenant_id,
            object_id: id,
            doc: Arc::clone(&entry.doc),
        })
    }

    async fn acquire_or_load(
        self: &Arc<Self>,
        repo: &dyn LiveObjectRepository,
        tenant_id: TenantId,
        record: &LiveObjectRecord,
    ) -> Result<Option<HubLease>, LiveObjectServiceError> {
        let id = record.id;

        if let Some(lease) = self.try_lease(tenant_id, id) {
            let mut guard = lease.doc.lock().await;

            if record.snapshot_seq > guard.contiguous_seq {
                let Some(state) = repo.load_state(tenant_id, id).await? else {
                    drop(guard);
                    self.evict(tenant_id, id);

                    return Ok(None);
                };

                replace_cached_doc(&mut guard, &state)?;
            } else if record.latest_seq > guard.contiguous_seq {
                let missed = repo
                    .load_updates_after(tenant_id, id, guard.contiguous_seq)
                    .await?;

                let has_gap = missed
                    .first()
                    .is_some_and(|first| first.seq > guard.contiguous_seq + 1);

                if has_gap {
                    let Some(state) = repo.load_state(tenant_id, id).await? else {
                        drop(guard);
                        self.evict(tenant_id, id);

                        return Ok(None);
                    };

                    replace_cached_doc(&mut guard, &state)?;
                } else {
                    for update in missed {
                        guard.doc.hydrate(&update.update_bytes)?;
                        guard.latest_seq = guard.latest_seq.max(update.seq);

                        if update.seq == guard.contiguous_seq + 1 {
                            guard.contiguous_seq = update.seq;
                        }

                        guard.byte_size = guard
                            .byte_size
                            .saturating_add(update.update_bytes.len() as u64);
                    }
                }
            }

            if record.snapshot_seq > guard.snapshot_seq {
                guard.snapshot_seq = record.snapshot_seq;
                guard.byte_size = record.byte_size;
            }

            drop(guard);

            return Ok(Some(lease));
        }

        let Some(state) = repo.load_state(tenant_id, id).await? else {
            return Ok(None);
        };

        let cached = build_cached_doc(&state)?;
        let new_doc = Arc::new(Mutex::new(cached));

        let mut docs = self
            .docs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if let Some(existing) = docs.get_mut(&(tenant_id, id)) {
            existing.subscribers += 1;

            return Ok(Some(HubLease {
                hub: Arc::clone(self),
                tenant_id,
                object_id: id,
                doc: Arc::clone(&existing.doc),
            }));
        }

        docs.insert(
            (tenant_id, id),
            HubEntry {
                subscribers: 1,
                doc: Arc::clone(&new_doc),
            },
        );

        Ok(Some(HubLease {
            hub: Arc::clone(self),
            tenant_id,
            object_id: id,
            doc: new_doc,
        }))
    }
}

fn state_contiguous_seq(state: &LiveObjectState) -> u64 {
    state
        .updates
        .last()
        .map(|update| update.seq)
        .unwrap_or_else(|| {
            state
                .snapshot
                .as_ref()
                .map(|snap| snap.snapshot_seq)
                .unwrap_or(0)
        })
}

fn build_cached_doc(state: &LiveObjectState) -> Result<CachedDoc, LiveCrdtError> {
    let doc = hydrate_live_doc(state)?;
    let contiguous_seq = state_contiguous_seq(state);
    let latest_seq = state.record.latest_seq.max(contiguous_seq);

    Ok(CachedDoc {
        doc,
        presence: LiveEphemeralStore::default(),
        latest_seq,
        contiguous_seq,
        snapshot_seq: state.record.snapshot_seq,
        byte_size: state.record.byte_size,
    })
}

fn replace_cached_doc(guard: &mut CachedDoc, state: &LiveObjectState) -> Result<(), LiveCrdtError> {
    let doc = hydrate_live_doc(state)?;
    let contiguous_seq = state_contiguous_seq(state);

    guard.doc = doc;
    guard.contiguous_seq = contiguous_seq;
    guard.latest_seq = state.record.latest_seq.max(contiguous_seq);
    guard.snapshot_seq = state.record.snapshot_seq;
    guard.byte_size = state.record.byte_size;

    Ok(())
}

struct TokenBucket {
    tokens: f64,
    capacity: f64,
    refill_per_sec: f64,
    last: Instant,
}

impl TokenBucket {
    fn new(rate_per_sec: u32) -> Self {
        let rate = f64::from(rate_per_sec.max(1));

        Self {
            tokens: rate,
            capacity: rate * 2.0,
            refill_per_sec: rate,
            last: Instant::now(),
        }
    }

    fn take(&mut self) -> bool {
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + elapsed * self.refill_per_sec).min(self.capacity);

        if self.tokens >= 1.0 {
            self.tokens -= 1.0;

            true
        } else {
            false
        }
    }
}

fn peer_presence_key(user_id: UserId, conn_id: u64) -> String {
    format!("peer:{user_id}:{conn_id}")
}

/// Real-time CRDT synchronization, authorization, snapshot loading, and compaction scheduler for LiveObjects.
pub struct LiveObjectService {
    node_id: Uuid,
    next_conn_id: AtomicU64,
    repo: Arc<dyn LiveObjectRepository>,
    bus: Arc<dyn LiveObjectBus>,
    authorization: Arc<AuthorizationService>,
    tasks: Option<Arc<dyn TaskRepository>>,
    task_wakeup: Option<Arc<Notify>>,
    hub: Arc<LiveDocHub>,
    config: LiveObjectServiceConfig,
}

impl LiveObjectService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        repo: Arc<dyn LiveObjectRepository>,
        bus: Arc<dyn LiveObjectBus>,
        authorization: Arc<AuthorizationService>,
        tasks: Option<Arc<dyn TaskRepository>>,
        task_wakeup: Option<Arc<Notify>>,
        config: LiveObjectServiceConfig,
    ) -> Self {
        Self {
            node_id: Uuid::new_v4(),
            next_conn_id: AtomicU64::new(1),
            repo,
            bus,
            authorization,
            tasks,
            task_wakeup,
            hub: Arc::new(LiveDocHub::default()),
            config,
        }
    }

    /// Returns the active service configuration limits.
    pub fn config(&self) -> &LiveObjectServiceConfig {
        &self.config
    }

    /// Serves one authenticated `/api/live/{id}/ws` binary WebSocket connection until disconnect.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, %object_id)
    )]
    pub async fn serve<T: LiveTransport>(
        &self,
        principal: &AuthenticatedPrincipal,
        object_id: LiveObjectId,
        mut transport: T,
    ) {
        let tenant_id = principal.tenant_id;
        let conn_id = self.next_conn_id.fetch_add(1, Ordering::Relaxed);

        let (record, mut writable) = match self.authorize_live_object(principal, object_id).await {
            Ok(Some(pair)) => pair,
            Ok(None) => {
                let _ = transport
                    .send(LiveServerMessage::Error {
                        client_tx_id: None,
                        code: LiveErrorCode::NotFound,
                        message: "live object not found".into(),
                    })
                    .await;

                transport.close().await;

                return;
            }
            Err(LiveObjectServiceError::Forbidden) => {
                let _ = transport
                    .send(LiveServerMessage::Error {
                        client_tx_id: None,
                        code: LiveErrorCode::Forbidden,
                        message: "access denied".into(),
                    })
                    .await;

                transport.close().await;

                return;
            }
            Err(error) => {
                let _ = transport
                    .send(LiveServerMessage::Error {
                        client_tx_id: None,
                        code: LiveErrorCode::Internal,
                        message: error.to_string(),
                    })
                    .await;

                transport.close().await;

                return;
            }
        };

        let mut ops = match self
            .bus
            .subscribe(tenant_id, LiveObjectChannel::Ops(object_id))
            .await
        {
            Ok(stream) => stream,
            Err(error) => {
                let _ = transport
                    .send(LiveServerMessage::Error {
                        client_tx_id: None,
                        code: LiveErrorCode::Internal,
                        message: error.to_string(),
                    })
                    .await;

                transport.close().await;

                return;
            }
        };

        let mut presence = match self
            .bus
            .subscribe(tenant_id, LiveObjectChannel::Presence(object_id))
            .await
        {
            Ok(stream) => stream,
            Err(error) => {
                let _ = transport
                    .send(LiveServerMessage::Error {
                        client_tx_id: None,
                        code: LiveErrorCode::Internal,
                        message: error.to_string(),
                    })
                    .await;

                transport.close().await;

                return;
            }
        };

        let mut control = match self
            .bus
            .subscribe(tenant_id, LiveObjectChannel::Control(object_id))
            .await
        {
            Ok(stream) => stream,
            Err(error) => {
                let _ = transport
                    .send(LiveServerMessage::Error {
                        client_tx_id: None,
                        code: LiveErrorCode::Internal,
                        message: error.to_string(),
                    })
                    .await;

                transport.close().await;

                return;
            }
        };

        let lease = match self
            .hub
            .acquire_or_load(self.repo.as_ref(), tenant_id, &record)
            .await
        {
            Ok(Some(lease)) => lease,
            Ok(None) => {
                let _ = transport
                    .send(LiveServerMessage::Error {
                        client_tx_id: None,
                        code: LiveErrorCode::NotFound,
                        message: "live object not found".into(),
                    })
                    .await;

                transport.close().await;

                return;
            }
            Err(error) => {
                let _ = transport
                    .send(LiveServerMessage::Error {
                        client_tx_id: None,
                        code: LiveErrorCode::Internal,
                        message: error.to_string(),
                    })
                    .await;

                transport.close().await;

                return;
            }
        };

        let version_vector = loop {
            match transport.recv().await {
                Some(Ok(LiveClientMessage::Sync { version_vector })) => break version_vector,
                Some(Ok(_)) => continue,
                Some(Err(_)) | None => {
                    drop(lease);
                    transport.close().await;

                    return;
                }
            }
        };

        let synced = match self
            .build_synced_message(&lease.doc, writable, &version_vector)
            .await
        {
            Ok(message) => message,
            Err(message) => {
                let _ = transport.send(message).await;

                drop(lease);
                transport.close().await;

                return;
            }
        };

        if transport.send(synced).await.is_err() {
            drop(lease);
            transport.close().await;

            return;
        }

        let mut update_budget = TokenBucket::new(self.config.max_updates_per_second);
        let mut presence_budget = TokenBucket::new(self.config.max_presence_per_second);

        loop {
            tokio::select! {
                biased;

                control_event = control.next() => match control_event {
                    Some(Ok(LiveObjectBusMessage::Control(control))) => match control {
                        LiveObjectControlEvent::Deleted => {
                            self.hub.evict(tenant_id, object_id);

                            let _ = transport
                                .send(LiveServerMessage::Closed {
                                    reason: LiveCloseReason::Deleted,
                                })
                                .await;

                            break;
                        }
                        LiveObjectControlEvent::AccessChanged => {
                            match self.authorize_live_object(principal, object_id).await {
                                Ok(Some((_, next_writable))) => {
                                    if next_writable != writable {
                                        writable = next_writable;

                                        if transport
                                            .send(LiveServerMessage::AccessUpdated { writable })
                                            .await
                                            .is_err()
                                        {
                                            break;
                                        }
                                    }
                                }
                                Ok(None) | Err(LiveObjectServiceError::Forbidden) => {
                                    let _ = transport
                                        .send(LiveServerMessage::Closed {
                                            reason: LiveCloseReason::AccessRevoked,
                                        })
                                        .await;

                                    break;
                                }
                                Err(error) => {
                                    tracing::warn!(
                                        tenant_id = %tenant_id,
                                        %object_id,
                                        %error,
                                        "closing live session after access re-evaluation failure",
                                    );

                                    break;
                                }
                            }
                        }
                        LiveObjectControlEvent::Compacted {
                            snapshot_seq,
                            byte_size,
                        } => {
                            let mut guard = lease.doc.lock().await;

                            if snapshot_seq > guard.snapshot_seq {
                                guard.snapshot_seq = snapshot_seq;
                                guard.byte_size = byte_size;
                            }
                        }
                    },
                    Some(Ok(_)) => continue,
                    Some(Err(error)) => {
                        tracing::warn!(
                            tenant_id = %tenant_id,
                            %object_id,
                            %error,
                            "closing live session after control bus error",
                        );

                        break;
                    }
                    None => {
                        tracing::warn!(
                            tenant_id = %tenant_id,
                            %object_id,
                            "closing live session after control bus stream closed",
                        );

                        break;
                    }
                },

                ops_event = ops.next() => match ops_event {
                    Some(Ok(LiveObjectBusMessage::Update {
                        origin_node_id,
                        origin_conn_id,
                        seq,
                        author_id,
                        payload,
                    })) => {
                        if origin_node_id == self.node_id && origin_conn_id == conn_id {
                            continue;
                        }

                        if origin_node_id != self.node_id {
                            let mut guard = lease.doc.lock().await;
                            let _ = guard.doc.hydrate(&payload);

                            if seq > guard.latest_seq {
                                guard.latest_seq = seq;

                                guard.byte_size =
                                    guard.byte_size.saturating_add(payload.len() as u64);
                            }

                            if seq == guard.contiguous_seq + 1 {
                                guard.contiguous_seq = seq;
                            }
                        }

                        if transport
                            .send(LiveServerMessage::Update {
                                seq,
                                author_id,
                                payload,
                            })
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(error)) => {
                        tracing::warn!(
                            tenant_id = %tenant_id,
                            %object_id,
                            %error,
                            "closing live session after ops bus error",
                        );

                        break;
                    }
                    None => {
                        tracing::warn!(
                            tenant_id = %tenant_id,
                            %object_id,
                            "closing live session after ops bus stream closed",
                        );

                        break;
                    }
                },

                presence_event = presence.next() => match presence_event {
                    Some(Ok(LiveObjectBusMessage::Presence {
                        origin_node_id,
                        origin_conn_id,
                        user_id,
                        client_id,
                        payload,
                    })) => {
                        if origin_node_id == self.node_id && origin_conn_id == conn_id {
                            continue;
                        }

                        if origin_node_id != self.node_id {
                            let guard = lease.doc.lock().await;
                            let _ = guard.presence.apply(&payload);
                        }

                        if transport
                            .send(LiveServerMessage::Presence {
                                user_id,
                                client_id,
                                payload,
                            })
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Some(Ok(_) | Err(_)) => continue,
                    None => {
                        tracing::warn!(
                            tenant_id = %tenant_id,
                            %object_id,
                            "closing live session after presence bus stream closed",
                        );

                        break;
                    }
                },

                received = transport.recv() => match received {
                    Some(Ok(command)) => {
                        let response = self
                            .handle_command(
                                principal,
                                object_id,
                                conn_id,
                                writable,
                                &lease.doc,
                                &mut update_budget,
                                &mut presence_budget,
                                command,
                            )
                            .await;

                        if let Some(reply) = response
                            && transport.send(reply).await.is_err()
                        {
                            break;
                        }
                    }
                    Some(Err(_)) | None => break,
                },
            }
        }

        self.clear_peer_presence(tenant_id, object_id, principal.user_id, conn_id)
            .await;

        drop(lease);
        transport.close().await;
    }

    /// Authorizes read access and exports a full binary snapshot for HTTP download.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, %object_id)
    )]
    pub async fn snapshot_bytes(
        &self,
        principal: &AuthenticatedPrincipal,
        object_id: LiveObjectId,
    ) -> Result<(u64, Vec<u8>), LiveObjectServiceError> {
        let Some((record, _writable)) = self.authorize_live_object(principal, object_id).await?
        else {
            return Err(LiveObjectServiceError::NotFound);
        };

        let Some(lease) = self
            .hub
            .acquire_or_load(self.repo.as_ref(), principal.tenant_id, &record)
            .await?
        else {
            return Err(LiveObjectServiceError::NotFound);
        };

        let guard = lease.doc.lock().await;
        let bytes = guard.doc.export_snapshot()?;

        Ok((guard.latest_seq, bytes))
    }

    /// Publishes a committed LiveObject update or control invalidation onto the bus and schedules compaction.
    pub(crate) async fn publish_effect(
        &self,
        tenant_id: TenantId,
        effect: LiveObjectEffectTask,
    ) -> Result<(), LiveObjectServiceError> {
        match effect {
            LiveObjectEffectTask::Update {
                live_object_id,
                seq,
                author_id,
                update_bytes,
            } => {
                self.bus
                    .publish(
                        tenant_id,
                        LiveObjectChannel::Ops(live_object_id),
                        LiveObjectBusMessage::Update {
                            origin_node_id: Uuid::nil(),
                            origin_conn_id: 0,
                            seq,
                            author_id,
                            payload: update_bytes,
                        },
                    )
                    .await?;

                if let Ok(Some(record)) = self.repo.get(tenant_id, live_object_id).await
                    && self.needs_compaction(
                        record.latest_seq,
                        record.snapshot_seq,
                        record.byte_size,
                    )
                {
                    self.enqueue_compaction(tenant_id, live_object_id).await;
                }
            }
            LiveObjectEffectTask::Control {
                live_object_id,
                event,
            } => {
                self.bus
                    .publish(
                        tenant_id,
                        LiveObjectChannel::Control(live_object_id),
                        LiveObjectBusMessage::Control(event),
                    )
                    .await?;
            }
        }

        Ok(())
    }

    /// Compacts a LiveObject's update log into a persisted snapshot when thresholds are exceeded.
    pub(crate) async fn compact_object(
        &self,
        tenant_id: TenantId,
        object_id: LiveObjectId,
        shallow_threshold_bytes: usize,
    ) -> Result<(), LiveObjectServiceError> {
        let Some(state) = self.repo.load_state(tenant_id, object_id).await? else {
            return Ok(());
        };

        let Some(last) = state.updates.last() else {
            return Ok(());
        };

        if last.seq <= state.record.snapshot_seq {
            return Ok(());
        }

        let below_update_threshold =
            (state.updates.len() as u64) < self.config.compaction_update_threshold;

        let below_byte_threshold = state.record.byte_size < self.config.compaction_bytes_threshold;

        if below_update_threshold && below_byte_threshold {
            return Ok(());
        }

        let target_seq = last.seq;
        let doc = hydrate_live_doc(&state)?;
        let full_snapshot = doc.export_snapshot()?;

        let compacted = if full_snapshot.len() > shallow_threshold_bytes {
            doc.export_shallow_snapshot()?
        } else {
            full_snapshot
        };

        let compacted_bytes = self
            .repo
            .compact(tenant_id, object_id, target_seq, compacted)
            .await?;

        if let Some(byte_size) = compacted_bytes {
            let _ = self
                .bus
                .publish(
                    tenant_id,
                    LiveObjectChannel::Control(object_id),
                    LiveObjectBusMessage::Control(LiveObjectControlEvent::Compacted {
                        snapshot_seq: target_seq,
                        byte_size,
                    }),
                )
                .await;
        }

        Ok(())
    }

    async fn build_synced_message(
        &self,
        cached: &Arc<Mutex<CachedDoc>>,
        writable: bool,
        version_vector: &[u8],
    ) -> Result<LiveServerMessage, LiveServerMessage> {
        let guard = cached.lock().await;

        let payload = guard
            .doc
            .export_sync_payload(version_vector)
            .map_err(|error| LiveServerMessage::Error {
                client_tx_id: None,
                code: LiveErrorCode::InvalidUpdate,
                message: error.to_string(),
            })?;

        let (sync_bytes, reset) = payload.into_parts();

        let sync = if sync_bytes.len() > self.config.inline_snapshot_limit_bytes {
            LiveOpenSync::FetchHttp {
                snapshot_seq: guard.latest_seq,
                reset,
            }
        } else {
            LiveOpenSync::Inline {
                bytes: sync_bytes,
                reset,
            }
        };

        let presence = guard.presence.encode_all();

        Ok(LiveServerMessage::Synced {
            writable,
            seq: guard.latest_seq,
            sync,
            presence,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn handle_command(
        &self,
        principal: &AuthenticatedPrincipal,
        object_id: LiveObjectId,
        conn_id: u64,
        writable: bool,
        cached: &Arc<Mutex<CachedDoc>>,
        update_budget: &mut TokenBucket,
        presence_budget: &mut TokenBucket,
        command: LiveClientMessage,
    ) -> Option<LiveServerMessage> {
        let tenant_id = principal.tenant_id;

        match command {
            LiveClientMessage::Sync { version_vector } => Some(
                match self
                    .build_synced_message(cached, writable, &version_vector)
                    .await
                {
                    Ok(synced) | Err(synced) => synced,
                },
            ),

            LiveClientMessage::Update {
                client_tx_id,
                payload,
            } => {
                if !update_budget.take() {
                    return Some(LiveServerMessage::Error {
                        client_tx_id: Some(client_tx_id),
                        code: LiveErrorCode::RateLimited,
                        message: "update rate limit exceeded".into(),
                    });
                }

                if payload.len() > self.config.max_update_bytes {
                    return Some(LiveServerMessage::Error {
                        client_tx_id: Some(client_tx_id),
                        code: LiveErrorCode::LimitExceeded,
                        message: "update exceeds maximum allowed size".into(),
                    });
                }

                if !writable {
                    return Some(LiveServerMessage::Error {
                        client_tx_id: Some(client_tx_id),
                        code: LiveErrorCode::ReadOnly,
                        message: "live object is read-only".into(),
                    });
                }

                if let Err(error) = LiveDoc::validate_bytes(&payload) {
                    return Some(LiveServerMessage::Error {
                        client_tx_id: Some(client_tx_id),
                        code: LiveErrorCode::InvalidUpdate,
                        message: error.to_string(),
                    });
                }

                {
                    let guard = cached.lock().await;

                    if guard.byte_size.saturating_add(payload.len() as u64)
                        > self.config.max_document_bytes as u64
                    {
                        return Some(LiveServerMessage::Error {
                            client_tx_id: Some(client_tx_id),
                            code: LiveErrorCode::LimitExceeded,
                            message: "live object exceeds maximum document size".into(),
                        });
                    }
                }

                let appended = {
                    let mut attempt = 0u8;

                    loop {
                        match self
                            .repo
                            .append_update(tenant_id, object_id, principal.user_id, payload.clone())
                            .await
                        {
                            Ok(record) => break record,
                            Err(LiveObjectRepositoryError::TransactionConflict)
                                if attempt + 1 < MAX_APPEND_CONFLICT_RETRIES =>
                            {
                                attempt += 1;

                                continue;
                            }
                            Err(LiveObjectRepositoryError::NotFound) => {
                                return Some(LiveServerMessage::Error {
                                    client_tx_id: Some(client_tx_id),
                                    code: LiveErrorCode::NotFound,
                                    message: "live object not found".into(),
                                });
                            }
                            Err(error) => {
                                return Some(LiveServerMessage::Error {
                                    client_tx_id: Some(client_tx_id),
                                    code: LiveErrorCode::Internal,
                                    message: error.to_string(),
                                });
                            }
                        }
                    }
                };

                let seq = appended.seq;

                let should_compact = {
                    let mut guard = cached.lock().await;
                    let _ = guard.doc.hydrate(&payload);
                    guard.latest_seq = guard.latest_seq.max(seq);

                    if seq == guard.contiguous_seq + 1 {
                        guard.contiguous_seq = seq;
                    }

                    guard.byte_size = guard.byte_size.saturating_add(payload.len() as u64);

                    self.needs_compaction(guard.latest_seq, guard.snapshot_seq, guard.byte_size)
                };

                let _ = self
                    .bus
                    .publish(
                        tenant_id,
                        LiveObjectChannel::Ops(object_id),
                        LiveObjectBusMessage::Update {
                            origin_node_id: self.node_id,
                            origin_conn_id: conn_id,
                            seq,
                            author_id: principal.user_id,
                            payload,
                        },
                    )
                    .await;

                if should_compact {
                    self.enqueue_compaction(tenant_id, object_id).await;
                }

                Some(LiveServerMessage::Ack { client_tx_id, seq })
            }

            LiveClientMessage::Presence { payload } => {
                if !presence_budget.take() || payload.len() > self.config.max_presence_bytes {
                    return None;
                }

                let key = peer_presence_key(principal.user_id, conn_id);

                let delta = {
                    let guard = cached.lock().await;

                    if payload.is_empty() {
                        guard.presence.delete(&key)
                    } else {
                        let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(&payload)
                        else {
                            return None;
                        };

                        if value.is_null() {
                            guard.presence.delete(&key)
                        } else {
                            let stamped = match value.as_object_mut() {
                                Some(obj) => {
                                    obj.insert(
                                        "userId".to_owned(),
                                        serde_json::Value::String(principal.user_id.to_string()),
                                    );

                                    value
                                }
                                None => serde_json::json!({
                                    "userId": principal.user_id.to_string(),
                                    "state": value,
                                }),
                            };

                            let Ok(encoded) = guard.presence.set(&key, &stamped) else {
                                return None;
                            };

                            encoded
                        }
                    }
                };

                let _ = self
                    .bus
                    .publish(
                        tenant_id,
                        LiveObjectChannel::Presence(object_id),
                        LiveObjectBusMessage::Presence {
                            origin_node_id: self.node_id,
                            origin_conn_id: conn_id,
                            user_id: principal.user_id,
                            client_id: conn_id,
                            payload: delta,
                        },
                    )
                    .await;

                None
            }
        }
    }

    async fn clear_peer_presence(
        &self,
        tenant_id: TenantId,
        object_id: LiveObjectId,
        user_id: UserId,
        conn_id: u64,
    ) {
        let key = peer_presence_key(user_id, conn_id);

        let Some(cached) = self.hub.get_cached(tenant_id, object_id) else {
            return;
        };

        let payload = {
            let guard = cached.lock().await;

            guard.presence.delete(&key)
        };

        let _ = self
            .bus
            .publish(
                tenant_id,
                LiveObjectChannel::Presence(object_id),
                LiveObjectBusMessage::Presence {
                    origin_node_id: self.node_id,
                    origin_conn_id: conn_id,
                    user_id,
                    client_id: conn_id,
                    payload,
                },
            )
            .await;
    }

    async fn authorize_live_object(
        &self,
        principal: &AuthenticatedPrincipal,
        object_id: LiveObjectId,
    ) -> Result<Option<(LiveObjectRecord, bool)>, LiveObjectServiceError> {
        let Some(record) = self.repo.get(principal.tenant_id, object_id).await? else {
            return Ok(None);
        };

        self.authorization
            .authorize(
                principal,
                &AccessRequirement::PluginInstance(record.plugin_instance_id),
            )
            .await?;

        let writable = principal.has_scope(ApiScope::Write.into());

        Ok(Some((record, writable)))
    }

    fn needs_compaction(&self, latest_seq: u64, snapshot_seq: u64, byte_size: u64) -> bool {
        latest_seq.saturating_sub(snapshot_seq) >= self.config.compaction_update_threshold
            || (latest_seq > snapshot_seq && byte_size >= self.config.compaction_bytes_threshold)
    }

    async fn enqueue_compaction(&self, tenant_id: TenantId, object_id: LiveObjectId) {
        let Some(tasks) = &self.tasks else {
            return;
        };

        let task = CompactLiveObjectTask {
            live_object_id: object_id,
        };

        let Ok(mut new_task) = into_new_task(tenant_id, &task, Utc::now()) else {
            return;
        };

        new_task.dedupe_key = Some(format!("live_object:compact:{object_id}"));

        if tasks.enqueue(vec![new_task]).await.is_ok()
            && let Some(wakeup) = &self.task_wakeup
        {
            wakeup.notify_one();
        }
    }
}
