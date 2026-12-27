use std::{collections::HashMap, sync::Arc};

use canopy_protocol::{PluginInstanceId, events::ClientMessage};
use futures::channel::mpsc;
use parking_lot::Mutex;

use super::{EventStreamError, HostBusEvent, HostLinkState};

/// Error returned when serving the host event bus stream.
#[derive(Debug, thiserror::Error)]
pub(crate) enum EventBusError {
    #[error("event bus stream is already connected")]
    AlreadyConnected,
    #[error(transparent)]
    Stream(#[from] EventStreamError),
}

/// Active event bus connection returned by [`EventBusState::connect`].
pub(crate) struct ConnectedEventStream<'a> {
    pub(crate) handle: EventStreamHandle<'a>,
    pub(crate) outbound_rx: mpsc::UnboundedReceiver<ClientMessage>,
    pub(crate) existing_subscribers: Vec<PluginInstanceId>,
}

/// Thread-safe subscription state for the host event bus.
#[derive(Clone, Default)]
pub(crate) struct EventBusState {
    inner: Arc<Mutex<EventBusStateInner>>,
}

impl EventBusState {
    pub(crate) fn is_connected(&self) -> bool {
        self.inner.lock().outbound_messages.is_some()
    }

    pub(crate) fn subscribe(
        &self,
        instance_id: PluginInstanceId,
        sender: mpsc::UnboundedSender<HostBusEvent>,
    ) {
        self.inner.lock().subscribe(instance_id, sender);
    }

    pub(crate) fn unsubscribe(&self, instance_id: PluginInstanceId) -> usize {
        self.inner.lock().unsubscribe(instance_id)
    }

    pub(crate) fn connect(&self) -> Result<ConnectedEventStream<'_>, EventBusError> {
        let mut guard = self.inner.lock();

        if guard.outbound_messages.is_some() {
            return Err(EventBusError::AlreadyConnected);
        }

        let (sender, outbound_rx) = mpsc::unbounded();
        let existing_subscribers = guard.subscriptions.keys().copied().collect();

        guard.outbound_messages = Some(sender);

        Ok(ConnectedEventStream {
            handle: EventStreamHandle { state: &self.inner },
            outbound_rx,
            existing_subscribers,
        })
    }
}

/// Guard for an active event bus connection that broadcasts disconnect on drop.
pub(crate) struct EventStreamHandle<'a> {
    state: &'a Mutex<EventBusStateInner>,
}

impl EventStreamHandle<'_> {
    pub(crate) fn send_to_subscriber(&self, instance_id: PluginInstanceId, message: HostBusEvent) {
        self.state.lock().send_to_subscriber(instance_id, message);
    }
}

impl Drop for EventStreamHandle<'_> {
    fn drop(&mut self) {
        let mut state = self.state.lock();

        state.outbound_messages = None;

        state.broadcast_all_subscribers(HostBusEvent::HostLinkStateChange {
            state: HostLinkState::Disconnected,
        });
    }
}

#[derive(Default)]
struct EventBusStateInner {
    subscriptions: HashMap<PluginInstanceId, mpsc::UnboundedSender<HostBusEvent>>,
    outbound_messages: Option<mpsc::UnboundedSender<ClientMessage>>,
}

impl EventBusStateInner {
    fn subscribe(
        &mut self,
        instance_id: PluginInstanceId,
        sender: mpsc::UnboundedSender<HostBusEvent>,
    ) {
        self.subscriptions.insert(instance_id, sender);

        if let Some(outbound) = &self.outbound_messages {
            let _ = outbound.unbounded_send(ClientMessage::Subscribe { instance_id });
        }
    }

    fn unsubscribe(&mut self, instance_id: PluginInstanceId) -> usize {
        if self.subscriptions.remove(&instance_id).is_some()
            && let Some(outbound) = &self.outbound_messages
        {
            let _ = outbound.unbounded_send(ClientMessage::Unsubscribe { instance_id });
        }

        self.subscriptions.len()
    }

    fn send_to_subscriber(&mut self, instance_id: PluginInstanceId, message: HostBusEvent) {
        if let Some(sender) = self.subscriptions.get(&instance_id)
            && sender.unbounded_send(message).is_err()
        {
            self.unsubscribe(instance_id);
        }
    }

    fn broadcast_all_subscribers(&mut self, message: HostBusEvent) {
        let mut dead = Vec::new();

        for (instance_id, sender) in &self.subscriptions {
            if sender.unbounded_send(message.clone()).is_err() {
                dead.push(*instance_id);
            }
        }

        for instance_id in dead {
            self.subscriptions.remove(&instance_id);
        }
    }
}
