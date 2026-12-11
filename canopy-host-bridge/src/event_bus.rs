use std::{collections::HashMap, sync::Arc};

use canopy_protocol::{
    PluginInstanceId,
    events::{ClientMessage, Event, EventStreamError},
};
use futures::channel::mpsc;
use parking_lot::Mutex;

/// Error returned when serving the host event bus stream.
#[derive(Debug, thiserror::Error)]
pub enum EventBusError {
    #[error("event bus stream is already connected")]
    AlreadyConnected,

    #[error(transparent)]
    Stream(#[from] EventStreamError),
}

/// Connection state of the host event bus link for a plugin instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostLinkState {
    Connected,
    Disconnected,
}

/// Event delivered from the host event bus to a subscribed plugin instance.
#[derive(Clone, Debug, PartialEq)]
pub enum HostBusEvent {
    HostLinkStateChange { state: HostLinkState },
    PluginEvent { event: Event },
}

/// Active event bus connection returned by [`EventBusState::connect`].
pub struct ConnectedEventStream<'a> {
    pub handle: EventStreamHandle<'a>,
    pub outbound_rx: mpsc::UnboundedReceiver<ClientMessage>,
    pub existing_subscribers: Vec<PluginInstanceId>,
}

/// Thread-safe subscription state for the host event bus.
#[derive(Clone, Default)]
pub struct EventBusState {
    inner: Arc<Mutex<EventBusStateInner>>,
}

impl EventBusState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Subscribes a plugin instance to host bus events.
    pub fn subscribe(
        &self,
        instance_id: PluginInstanceId,
        sender: mpsc::UnboundedSender<HostBusEvent>,
    ) {
        self.inner.lock().subscribe(instance_id, sender);
    }

    /// Unsubscribes a plugin instance from host bus events.
    pub fn unsubscribe(&self, instance_id: PluginInstanceId) {
        self.inner.lock().unsubscribe(instance_id);
    }

    /// Attaches a new outbound channel and snapshots current subscribers, failing if already connected.
    pub fn connect(&self) -> Result<ConnectedEventStream<'_>, EventBusError> {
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

/// Guard for an active event bus connection that dispatches subscriber events and broadcasts disconnect on drop.
pub struct EventStreamHandle<'a> {
    state: &'a Mutex<EventBusStateInner>,
}

impl EventStreamHandle<'_> {
    /// Sends an event to a single subscribed plugin instance.
    pub fn send_to_subscriber(&self, instance_id: PluginInstanceId, message: HostBusEvent) {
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
        if self.subscriptions.insert(instance_id, sender).is_none() {
            self.send_client_message(ClientMessage::Subscribe { instance_id });
        }
    }

    fn unsubscribe(&mut self, instance_id: PluginInstanceId) {
        if self.subscriptions.remove(&instance_id).is_some() {
            self.send_client_message(ClientMessage::Unsubscribe { instance_id });
        }
    }

    fn send_client_message(&self, message: ClientMessage) {
        let Some(outbound) = self.outbound_messages.as_ref() else {
            return;
        };

        if let Err(error) = outbound.unbounded_send(message) {
            tracing::warn!(?error, "failed to send message to event bus stream");
        }
    }

    fn send_to_subscriber(&self, instance_id: PluginInstanceId, message: HostBusEvent) {
        let Some(subscriber) = self.subscriptions.get(&instance_id) else {
            tracing::warn!(?instance_id, "received a host bus event with no subscriber");
            return;
        };

        if let Err(send_error) = subscriber.unbounded_send(message) {
            tracing::warn!(
                ?instance_id,
                ?send_error,
                "attempted to send a message to a dead plugin instance"
            );
        }
    }

    fn broadcast_all_subscribers(&self, event: HostBusEvent) {
        for (&instance_id, subscriber) in &self.subscriptions {
            if let Err(send_error) = subscriber.unbounded_send(event.clone()) {
                tracing::warn!(
                    ?instance_id,
                    ?send_error,
                    "attempted to broadcast event to a dead plugin instance"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use canopy_protocol::PluginInstanceId;
    use futures::channel::mpsc;
    use uuid::Uuid;

    use super::{EventBusError, EventBusState, HostBusEvent, HostLinkState};

    #[test]
    fn rejects_concurrent_connect_until_handle_is_dropped() {
        let state = EventBusState::new();
        let instance_id = PluginInstanceId::from(Uuid::new_v4());
        let (tx, mut rx) = mpsc::unbounded();

        state.subscribe(instance_id, tx);

        let first = state.connect().unwrap();

        assert_eq!(first.existing_subscribers, vec![instance_id]);

        assert!(matches!(
            state.connect(),
            Err(EventBusError::AlreadyConnected)
        ));

        drop(first);

        assert_eq!(
            rx.try_recv().ok(),
            Some(HostBusEvent::HostLinkStateChange {
                state: HostLinkState::Disconnected,
            })
        );

        let second = state.connect().unwrap();

        assert_eq!(second.existing_subscribers, vec![instance_id]);
    }
}
