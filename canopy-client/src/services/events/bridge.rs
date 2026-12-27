use std::{pin::pin, sync::Arc, time::Duration};

use backon::{DefaultSleeper, ExponentialBuilder, Retryable, Sleeper};
use canopy_protocol::{
    PluginInstanceId,
    events::{ClientMessage, EventSource, ServerMessage},
};
use futures::{
    Sink, Stream, StreamExt, TryStreamExt,
    channel::mpsc,
    future::{self, AbortHandle, Abortable, Either},
    stream,
};
use parking_lot::Mutex;

use super::{
    EventBusError, EventConnector, EventStreamError, EventSubscription, HostBusEvent,
    HostLinkState,
    bus::{ConnectedEventStream, EventBusState},
};

const INITIAL_RECONNECT_DELAY: Duration = Duration::from_secs(1);
const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(30);

#[derive(Default)]
struct EventRunnerState {
    connector: Option<Arc<dyn EventConnector>>,
    active_loop: Option<AbortHandle>,
}

/// Routes server event bus subscriptions and fan-out to mounted plugin instances, lazily
/// managing a reconnecting event loop while at least one subscription is active.
#[derive(Default)]
pub struct PluginHostBridge {
    event_bus_state: EventBusState,
    runner: Mutex<EventRunnerState>,
}

impl PluginHostBridge {
    /// Creates a [`PluginHostBridge`] backed by `connector` for lazy event-loop management.
    pub fn with_connector(connector: Arc<dyn EventConnector>) -> Self {
        Self {
            event_bus_state: EventBusState::default(),
            runner: Mutex::new(EventRunnerState {
                connector: Some(connector),
                active_loop: None,
            }),
        }
    }

    /// Returns the current host event bus link state.
    pub fn link_state(&self) -> HostLinkState {
        if self.event_bus_state.is_connected() {
            HostLinkState::Connected
        } else {
            HostLinkState::Disconnected
        }
    }

    /// Subscribes `instance_id` to live host bus events, starting the reconnect loop if needed.
    pub fn subscribe_handle(self: &Arc<Self>, instance_id: PluginInstanceId) -> EventSubscription {
        let (tx, rx) = mpsc::unbounded();

        self.event_bus_state.subscribe(instance_id, tx);
        self.ensure_running();

        EventSubscription::new(instance_id, Arc::clone(self), rx)
    }

    /// Unsubscribes `instance_id` and stops the reconnect loop when no subscribers remain.
    pub fn unsubscribe(&self, instance_id: PluginInstanceId) {
        if self.event_bus_state.unsubscribe(instance_id) == 0 {
            self.stop();
        }
    }

    /// Stops any active background reconnect loop immediately.
    pub fn stop(&self) {
        if let Some(handle) = self.runner.lock().active_loop.take() {
            handle.abort();
        }
    }

    fn ensure_running(self: &Arc<Self>) {
        let mut runner = self.runner.lock();

        if runner.active_loop.is_some() {
            return;
        }

        let Some(connector) = runner.connector.clone() else {
            return;
        };

        #[cfg(not(target_arch = "wasm32"))]
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };

        let (abort, abort_reg) = AbortHandle::new_pair();
        runner.active_loop = Some(abort);

        let bridge = Arc::clone(self);

        let task = async move {
            let loop_fut = async move {
                loop {
                    let backoff = ExponentialBuilder::default()
                        .with_min_delay(INITIAL_RECONNECT_DELAY)
                        .with_max_delay(MAX_RECONNECT_DELAY)
                        .without_max_times();

                    let stream = match (|| connector.connect()).retry(backoff).await {
                        Ok(stream) => stream,
                        Err(_) => continue,
                    };

                    let _ = bridge.broadcast_event_stream(stream).await;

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

    /// Serves a bidirectional event bus transport until either half ends or errors.
    pub async fn broadcast_event_stream<S>(&self, event_bus: S) -> Result<(), EventBusError>
    where
        S: Stream<Item = Result<ServerMessage, EventStreamError>>
            + Sink<ClientMessage, Error = EventStreamError>,
    {
        let ConnectedEventStream {
            handle,
            outbound_rx,
            existing_subscribers,
        } = self.event_bus_state.connect()?;

        let (tx, rx) = event_bus.split();

        let receive_loop = pin!(rx.try_for_each(|server_message| {
            match server_message {
                ServerMessage::Subscribed { instance_id } => {
                    handle.send_to_subscriber(
                        instance_id,
                        HostBusEvent::HostLinkStateChange {
                            state: HostLinkState::Connected,
                        },
                    );
                }
                ServerMessage::Unsubscribed { .. } => {}
                ServerMessage::Event(event) => match &event.source {
                    EventSource::PluginInstance { instance_id } => {
                        handle
                            .send_to_subscriber(*instance_id, HostBusEvent::PluginEvent { event });
                    }
                },
                ServerMessage::Error { .. } => {}
            }

            future::ready(Ok(()))
        }));

        let replay = stream::iter(
            existing_subscribers
                .into_iter()
                .map(|instance_id| ClientMessage::Subscribe { instance_id }),
        );

        let send_loop = pin!(replay.chain(outbound_rx).map(Ok).forward(tx));

        let result = match future::select(receive_loop, send_loop).await {
            Either::Left((result, _)) | Either::Right((result, _)) => result,
        };

        result.map_err(EventBusError::Stream)
    }
}

impl Drop for PluginHostBridge {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex as StdMutex};

    use canopy_protocol::events::{Event, EventSource};
    use futures::{SinkExt, StreamExt, channel::mpsc};
    use serde_json::json;

    use super::*;
    use crate::services::events::{BoxEventStream, MockEventConnector};

    struct ChannelEventBus {
        inbound: mpsc::UnboundedReceiver<Result<ServerMessage, EventStreamError>>,
        outbound: mpsc::UnboundedSender<ClientMessage>,
    }

    impl Stream for ChannelEventBus {
        type Item = Result<ServerMessage, EventStreamError>;

        fn poll_next(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Self::Item>> {
            std::pin::Pin::new(&mut self.inbound).poll_next(cx)
        }
    }

    impl Sink<ClientMessage> for ChannelEventBus {
        type Error = EventStreamError;

        fn poll_ready(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), Self::Error>> {
            std::task::Poll::Ready(Ok(()))
        }

        fn start_send(
            self: std::pin::Pin<&mut Self>,
            item: ClientMessage,
        ) -> Result<(), Self::Error> {
            self.outbound
                .unbounded_send(item)
                .map_err(|err| EventStreamError::Transport(err.into()))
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
            self.outbound.close_channel();
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn replays_subscriptions_delivers_events_and_notifies_disconnect() {
        let bridge = Arc::new(PluginHostBridge::default());
        let instance_id = PluginInstanceId::from(uuid::Uuid::new_v4());
        let mut sub = bridge.subscribe_handle(instance_id);

        assert_eq!(bridge.link_state(), HostLinkState::Disconnected);

        let (mut server_tx, server_rx) = mpsc::unbounded();
        let (client_tx, mut client_rx) = mpsc::unbounded();

        let bus = ChannelEventBus {
            inbound: server_rx,
            outbound: client_tx,
        };

        let bridge_task = {
            let bridge = Arc::clone(&bridge);
            tokio::spawn(async move { bridge.broadcast_event_stream(bus).await })
        };

        assert_eq!(
            client_rx.next().await,
            Some(ClientMessage::Subscribe { instance_id }),
        );

        assert_eq!(bridge.link_state(), HostLinkState::Connected);

        server_tx
            .send(Ok(ServerMessage::Subscribed { instance_id }))
            .await
            .unwrap();

        assert_eq!(
            sub.next().await,
            Some(HostBusEvent::HostLinkStateChange {
                state: HostLinkState::Connected,
            }),
        );

        let event = Event {
            name: "todo.updated".to_owned(),
            source: EventSource::PluginInstance { instance_id },
            payload: json!({ "done": true }),
        };

        server_tx
            .send(Ok(ServerMessage::Event(event.clone())))
            .await
            .unwrap();

        assert_eq!(sub.next().await, Some(HostBusEvent::PluginEvent { event }));

        drop(server_tx);

        bridge_task.await.unwrap().unwrap();

        assert_eq!(bridge.link_state(), HostLinkState::Disconnected);

        assert_eq!(
            sub.next().await,
            Some(HostBusEvent::HostLinkStateChange {
                state: HostLinkState::Disconnected,
            }),
        );
    }

    #[tokio::test]
    async fn auto_starts_on_first_subscription_and_stops_when_last_drops() {
        let (mut server_tx, server_rx) = mpsc::unbounded();
        let (client_tx, mut client_rx) = mpsc::unbounded();

        let bus: StdMutex<Option<BoxEventStream>> =
            StdMutex::new(Some(Box::pin(ChannelEventBus {
                inbound: server_rx,
                outbound: client_tx,
            })));

        let mut connector = MockEventConnector::new();

        connector.expect_connect().once().returning(move || {
            bus.lock()
                .unwrap()
                .take()
                .ok_or_else(|| EventStreamError::Transport(anyhow::anyhow!("disconnected")))
        });

        let bridge = Arc::new(PluginHostBridge::with_connector(Arc::new(connector)));
        let instance_id = PluginInstanceId::from(uuid::Uuid::new_v4());

        assert!(bridge.runner.lock().active_loop.is_none());

        let mut sub = bridge.subscribe_handle(instance_id);

        assert!(bridge.runner.lock().active_loop.is_some());

        assert_eq!(
            client_rx.next().await,
            Some(ClientMessage::Subscribe { instance_id }),
        );

        server_tx
            .send(Ok(ServerMessage::Subscribed { instance_id }))
            .await
            .unwrap();

        assert_eq!(
            sub.next().await,
            Some(HostBusEvent::HostLinkStateChange {
                state: HostLinkState::Connected,
            }),
        );

        drop(sub);

        assert!(bridge.runner.lock().active_loop.is_none());
    }
}
