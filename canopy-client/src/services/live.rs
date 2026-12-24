//! Client-side LiveObject CRDT replica manager, binary `/api/live/{id}/ws` transport, and ref-counted handles.

use std::{
    collections::{BTreeMap, HashMap},
    pin::Pin,
};

use async_trait::async_trait;
use canopy_live_crdt::{LiveCrdtError, LiveDiffBatch};
use canopy_protocol::{
    LiveObjectId,
    live::{LiveClientMessage, LiveServerMessage},
};
use futures::{Sink, Stream, channel::mpsc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

mod client;
pub(crate) mod websocket;

pub use client::LiveObjectClient;

/// Errors returned by [`LiveObjectClient`] operations.
#[derive(Debug, thiserror::Error)]
pub enum LiveObjectError {
    #[error("live object handle not found")]
    HandleNotFound,
    #[error("live object is read-only")]
    ReadOnly,
    #[error("authentication required")]
    Unauthorized,
    #[error("live object error: {0}")]
    Failed(#[source] anyhow::Error),
}

impl From<LiveCrdtError> for LiveObjectError {
    fn from(error: LiveCrdtError) -> Self {
        Self::Failed(error.into())
    }
}

impl From<LiveStreamError> for LiveObjectError {
    fn from(error: LiveStreamError) -> Self {
        match error {
            LiveStreamError::Unauthorized => Self::Unauthorized,
            LiveStreamError::Transport(error) => Self::Failed(error),
        }
    }
}

/// Initial hydrated state returned by [`LiveObjectClient::open`].
#[derive(Debug, Clone)]
pub struct LiveOpenSnapshot {
    pub handle_id: String,
    pub object_id: LiveObjectId,
    pub writable: bool,
    pub pending_writes: bool,
    pub seq: u64,
    pub sync_state: LiveSyncState,
    pub snapshot: Value,
    pub presence: BTreeMap<String, Value>,
    pub can_undo: bool,
    pub can_redo: bool,
}

/// Result of a local undo or redo call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveUndoRedoOutcome {
    pub applied: bool,
    pub can_undo: bool,
    pub can_redo: bool,
}

/// Synchronization state of an open LiveObject handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveSyncState {
    Loading,
    Synced,
    Offline,
    Error,
    Closed,
}

/// Real-time events pushed to an open LiveObject handle stream.
#[derive(Clone, Debug)]
pub enum LiveHandleEvent {
    Diff {
        batch: LiveDiffBatch,
        created_tree_nodes: HashMap<String, String>,
        can_undo: bool,
        can_redo: bool,
    },
    Reset {
        snapshot: Value,
        presence: BTreeMap<String, Value>,
        writable: bool,
        pending_writes: bool,
        can_undo: bool,
        can_redo: bool,
    },
    Presence {
        peers: BTreeMap<String, Value>,
    },
    State {
        state: LiveSyncState,
        writable: bool,
        pending_writes: bool,
        can_undo: bool,
        can_redo: bool,
        error: Option<String>,
    },
}

/// Transport or codec error on a `/api/live/{id}/ws` stream.
#[derive(Debug, thiserror::Error)]
pub enum LiveStreamError {
    #[error("authentication required")]
    Unauthorized,
    #[error(transparent)]
    Transport(#[from] anyhow::Error),
}

/// Bidirectional stream of `/api/live/{id}/ws` protocol messages.
#[cfg(not(target_arch = "wasm32"))]
pub trait LiveStream:
    Stream<Item = Result<LiveServerMessage, LiveStreamError>>
    + Sink<LiveClientMessage, Error = LiveStreamError>
    + Send
    + Unpin
{
}

#[cfg(not(target_arch = "wasm32"))]
impl<T> LiveStream for T where
    T: Stream<Item = Result<LiveServerMessage, LiveStreamError>>
        + Sink<LiveClientMessage, Error = LiveStreamError>
        + Send
        + Unpin
{
}

/// Bidirectional stream of `/api/live/{id}/ws` protocol messages.
#[cfg(target_arch = "wasm32")]
pub trait LiveStream:
    Stream<Item = Result<LiveServerMessage, LiveStreamError>>
    + Sink<LiveClientMessage, Error = LiveStreamError>
    + Unpin
{
}

#[cfg(target_arch = "wasm32")]
impl<T> LiveStream for T where
    T: Stream<Item = Result<LiveServerMessage, LiveStreamError>>
        + Sink<LiveClientMessage, Error = LiveStreamError>
        + Unpin
{
}

/// Type-erased bidirectional [`LiveStream`].
pub type BoxLiveStream = Pin<Box<dyn LiveStream>>;

/// Outbound port establishing a `/api/live/{id}/ws` binary WebSocket stream.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
pub trait LiveConnector: Send + Sync + 'static {
    async fn connect(&self, object_id: LiveObjectId) -> Result<BoxLiveStream, LiveStreamError>;
}

/// Active subscription stream for an opened LiveObject handle.
#[derive(Debug)]
pub struct LiveHandleStream {
    receiver: mpsc::UnboundedReceiver<LiveHandleEvent>,
}

impl LiveHandleStream {
    pub(crate) fn new(receiver: mpsc::UnboundedReceiver<LiveHandleEvent>) -> Self {
        Self { receiver }
    }
}

impl Stream for LiveHandleStream {
    type Item = LiveHandleEvent;

    fn poll_next(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        Pin::new(&mut self.receiver).poll_next(cx)
    }
}
