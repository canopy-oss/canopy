use std::pin::pin;

use canopy_protocol::{
    PluginInstanceId,
    events::{ClientMessage, EventSource, EventStreamError, ServerMessage},
};
use futures::{
    Sink, Stream, StreamExt, TryStreamExt,
    channel::mpsc,
    future::{self, Either},
    stream,
};

use crate::{
    EventBusError, HostBridgeEvent, HostBusEvent, HostLinkState, OutboundConnection,
    event_bus::{ConnectedEventStream, EventBusState},
};

/// Dispatches inbound plugin RPC requests to an [`OutboundConnection`] and routes host bus events.
pub struct PluginHostBridge<O: OutboundConnection> {
    outbound_connection: O,
    event_bus_state: EventBusState,
}

impl<O> PluginHostBridge<O>
where
    O: OutboundConnection,
{
    pub fn new(outbound_connection: O) -> Self {
        Self {
            outbound_connection,
            event_bus_state: EventBusState::new(),
        }
    }

    /// Subscribes a plugin instance to stream events.
    pub fn subscribe(
        &self,
        instance: PluginInstanceId,
        sender: mpsc::UnboundedSender<HostBusEvent>,
    ) {
        self.event_bus_state.subscribe(instance, sender);
    }

    /// Unsubscribes a plugin instance from stream events.
    pub fn unsubscribe(&self, instance: PluginInstanceId) {
        self.event_bus_state.unsubscribe(instance);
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
                ServerMessage::Unsubscribed { instance_id } => {
                    tracing::debug!(?instance_id, "event bus unsubscribe confirmed")
                }
                ServerMessage::Event(event) => match &event.source {
                    EventSource::PluginInstance { instance_id } => {
                        handle
                            .send_to_subscriber(*instance_id, HostBusEvent::PluginEvent { event });
                    }
                },
                ServerMessage::Error { message } => {
                    tracing::error!(?message, "received error from event bus")
                }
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
            Either::Left((result, _send_loop)) => result,
            Either::Right((result, _receive_loop)) => result,
        };

        result.map_err(EventBusError::from)
    }

    /// Serves an inbound host bridge event stream until it closes, dispatching RPC requests concurrently.
    pub async fn serve_connection<S>(&self, events: S)
    where
        S: Stream<Item = HostBridgeEvent>,
    {
        events
            .for_each_concurrent(None, |event| async move {
                match event {
                    HostBridgeEvent::PluginConnected {
                        instance_id,
                        event_sender,
                    } => {
                        self.event_bus_state.subscribe(instance_id, event_sender);
                    }

                    HostBridgeEvent::PluginDisconnected { instance_id } => {
                        self.event_bus_state.unsubscribe(instance_id);
                    }

                    HostBridgeEvent::RpcRequest(inbound) => {
                        let result = self
                            .outbound_connection
                            .send_request(&inbound.connection_id, inbound.request)
                            .await;

                        let _ = inbound.respond.send(result);
                    }
                }
            })
            .await;
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashSet,
        pin::Pin,
        task::{Context, Poll},
    };

    use anyhow::anyhow;
    use canopy_protocol::{
        PluginInstanceId,
        events::{ClientMessage, EventStreamError, ServerMessage},
    };
    use futures::{
        Sink, Stream, StreamExt,
        channel::{mpsc, oneshot},
        stream,
    };
    use mockall::predicate::eq;
    use serde_json::{Value, json};
    use uuid::Uuid;

    use super::PluginHostBridge;
    use crate::{
        EventBusError, HostBridgeEvent, HostBusEvent, HostLinkState, InboundRpcRequest,
        MockOutboundConnection, PluginStatus, RpcCode, RpcError, RpcRequest,
    };

    struct MockEventBus {
        inbound: mpsc::UnboundedReceiver<Result<ServerMessage, EventStreamError>>,
        outbound: mpsc::UnboundedSender<ClientMessage>,
    }

    impl MockEventBus {
        fn pair() -> (
            Self,
            mpsc::UnboundedSender<Result<ServerMessage, EventStreamError>>,
            mpsc::UnboundedReceiver<ClientMessage>,
        ) {
            let (server_tx, inbound) = mpsc::unbounded();
            let (outbound, client_rx) = mpsc::unbounded();

            (Self { inbound, outbound }, server_tx, client_rx)
        }
    }

    impl Stream for MockEventBus {
        type Item = Result<ServerMessage, EventStreamError>;

        fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            Pin::new(&mut self.inbound).poll_next(cx)
        }
    }

    impl Sink<ClientMessage> for MockEventBus {
        type Error = EventStreamError;

        fn poll_ready(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn start_send(self: Pin<&mut Self>, item: ClientMessage) -> Result<(), Self::Error> {
            let _ = self.outbound.unbounded_send(item);

            Ok(())
        }

        fn poll_flush(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn poll_close(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            self.outbound.close_channel();

            Poll::Ready(Ok(()))
        }
    }

    fn inbound_request(
        connection_id: &str,
        request_id: Uuid,
        function: &str,
        data: Value,
    ) -> (HostBridgeEvent, oneshot::Receiver<Result<Value, RpcError>>) {
        let (respond, rx) = oneshot::channel();

        let request = InboundRpcRequest {
            connection_id: connection_id.into(),
            request: RpcRequest {
                request_id,
                function: function.into(),
                data,
            },
            respond,
        };

        (HostBridgeEvent::RpcRequest(request), rx)
    }

    #[tokio::test]
    async fn routes_multiple_requests_and_preserves_connection_ids() {
        let first_id = Uuid::new_v4();
        let second_id = Uuid::new_v4();

        let (first_req, resp_rx_1) = inbound_request(
            "instance-a",
            first_id,
            "create",
            json!({ "title": "first" }),
        );

        let (second_req, resp_rx_2) = inbound_request("instance-b", second_id, "list", json!(null));

        let mut outbound = MockOutboundConnection::new();

        outbound
            .expect_send_request()
            .withf(move |connection_id, request| {
                connection_id == "instance-a"
                    && request.request_id == first_id
                    && request.function == "create"
            })
            .once()
            .returning(|connection_id, request| {
                let connection_id = connection_id.to_owned();

                Box::pin(async move {
                    Ok(json!({
                        "connection_id": connection_id,
                        "echo": request.data,
                    }))
                })
            });

        outbound
            .expect_send_request()
            .withf(move |connection_id, request| {
                connection_id == "instance-b"
                    && request.request_id == second_id
                    && request.function == "list"
            })
            .once()
            .returning(|connection_id, request| {
                let connection_id = connection_id.to_owned();

                Box::pin(async move {
                    Ok(json!({
                        "connection_id": connection_id,
                        "echo": request.data,
                    }))
                })
            });

        let handler = PluginHostBridge::new(outbound);

        handler
            .serve_connection(stream::iter([first_req, second_req]))
            .await;

        assert_eq!(
            resp_rx_1.await.unwrap().unwrap(),
            json!({ "connection_id": "instance-a", "echo": { "title": "first" } })
        );

        assert_eq!(
            resp_rx_2.await.unwrap().unwrap(),
            json!({ "connection_id": "instance-b", "echo": null })
        );
    }

    #[tokio::test]
    async fn forwards_outbound_errors_unchanged() {
        let (first_req, first_rx) =
            inbound_request("instance-a", Uuid::new_v4(), "create", json!(null));

        let (second_req, second_rx) =
            inbound_request("instance-a", Uuid::new_v4(), "validate", json!(null));

        let mut outbound = MockOutboundConnection::new();

        outbound
            .expect_send_request()
            .with(eq("instance-a"), mockall::predicate::always())
            .once()
            .returning(|_, _| Box::pin(async { Err(RpcError::Other(anyhow!("offline"))) }));

        outbound
            .expect_send_request()
            .with(eq("instance-a"), mockall::predicate::always())
            .once()
            .returning(|_, _| {
                Box::pin(async {
                    Err(RpcError::Plugin(PluginStatus::new(
                        RpcCode::InvalidArgument,
                        "empty title",
                    )))
                })
            });

        let handler = PluginHostBridge::new(outbound);

        handler
            .serve_connection(stream::iter([first_req, second_req]))
            .await;

        assert!(matches!(
            first_rx.await.unwrap(),
            Err(RpcError::Other(error)) if error.to_string() == "offline"
        ));

        assert!(matches!(
            second_rx.await.unwrap(),
            Err(RpcError::Plugin(status))
                if status == PluginStatus::new(RpcCode::InvalidArgument, "empty title")
        ));
    }

    #[tokio::test]
    async fn dropped_response_channel_does_not_abort_subsequent_requests() {
        let (first_req, dropped_rx) =
            inbound_request("instance-a", Uuid::new_v4(), "first", json!(null));
        drop(dropped_rx);

        let (second_req, ok_rx) =
            inbound_request("instance-a", Uuid::new_v4(), "second", json!("ok"));

        let mut outbound = MockOutboundConnection::new();

        outbound
            .expect_send_request()
            .times(2)
            .returning(|_, request| Box::pin(async move { Ok(request.data) }));

        let handler = PluginHostBridge::new(outbound);

        handler
            .serve_connection(stream::iter([first_req, second_req]))
            .await;

        assert_eq!(ok_rx.await.unwrap().unwrap(), json!("ok"));
    }

    #[tokio::test]
    async fn dispatches_requests_concurrently() {
        let (gate_tx, gate_rx) = oneshot::channel::<()>();

        let (slow_req, slow_rx) =
            inbound_request("instance-a", Uuid::new_v4(), "slow", json!(null));

        let (fast_req, fast_rx) =
            inbound_request("instance-a", Uuid::new_v4(), "fast", json!(null));

        let mut outbound = MockOutboundConnection::new();

        outbound
            .expect_send_request()
            .withf(|_, request| request.function == "slow")
            .once()
            .return_once(move |_, _| {
                Box::pin(async move {
                    let _ = gate_rx.await;

                    Ok(json!("slow"))
                })
            });

        outbound
            .expect_send_request()
            .withf(|_, request| request.function == "fast")
            .once()
            .return_once(|_, _| Box::pin(async move { Ok(json!("fast")) }));

        let handler = PluginHostBridge::new(outbound);

        let ((), (fast_response, slow_response)) = tokio::join!(
            handler.serve_connection(stream::iter([slow_req, fast_req])),
            async move {
                let fast_response = fast_rx.await.unwrap();

                gate_tx.send(()).unwrap();

                let slow_response = slow_rx.await.unwrap();

                (fast_response, slow_response)
            }
        );

        assert_eq!(fast_response.unwrap(), json!("fast"));
        assert_eq!(slow_response.unwrap(), json!("slow"));
    }

    #[tokio::test]
    async fn replays_existing_subscriptions_on_connect_and_notifies_disconnected_on_drop() {
        let handler = PluginHostBridge::new(MockOutboundConnection::new());

        let first_instance = PluginInstanceId::from(Uuid::new_v4());
        let second_instance = PluginInstanceId::from(Uuid::new_v4());

        let (first_tx, mut first_rx) = mpsc::unbounded();
        let (second_tx, mut second_rx) = mpsc::unbounded();

        handler.subscribe(first_instance, first_tx);
        handler.subscribe(second_instance, second_tx);

        let (event_bus, server_tx, mut client_rx) = MockEventBus::pair();

        let (stream_result, replayed) =
            tokio::join!(handler.broadcast_event_stream(event_bus), async move {
                let first_msg = client_rx.next().await.unwrap();
                let second_msg = client_rx.next().await.unwrap();

                server_tx
                    .unbounded_send(Ok(ServerMessage::Subscribed {
                        instance_id: first_instance,
                    }))
                    .unwrap();

                server_tx
                    .unbounded_send(Ok(ServerMessage::Subscribed {
                        instance_id: second_instance,
                    }))
                    .unwrap();

                assert_eq!(
                    first_rx.next().await,
                    Some(HostBusEvent::HostLinkStateChange {
                        state: HostLinkState::Connected,
                    })
                );

                assert_eq!(
                    second_rx.next().await,
                    Some(HostBusEvent::HostLinkStateChange {
                        state: HostLinkState::Connected,
                    })
                );

                drop(server_tx);

                assert_eq!(
                    first_rx.next().await,
                    Some(HostBusEvent::HostLinkStateChange {
                        state: HostLinkState::Disconnected,
                    })
                );

                assert_eq!(
                    second_rx.next().await,
                    Some(HostBusEvent::HostLinkStateChange {
                        state: HostLinkState::Disconnected,
                    })
                );

                [first_msg, second_msg]
                    .into_iter()
                    .map(|msg| match msg {
                        ClientMessage::Subscribe { instance_id } => instance_id,
                        other => panic!("unexpected client message: {other:?}"),
                    })
                    .collect::<HashSet<_>>()
            });

        assert!(stream_result.is_ok());

        assert_eq!(replayed, HashSet::from([first_instance, second_instance]));
    }

    #[tokio::test]
    async fn replays_remaining_subscriptions_on_reconnect() {
        let handler = PluginHostBridge::new(MockOutboundConnection::new());

        let kept_instance = PluginInstanceId::from(Uuid::new_v4());
        let removed_instance = PluginInstanceId::from(Uuid::new_v4());

        let (kept_tx, mut kept_rx) = mpsc::unbounded();
        let (removed_tx, _removed_rx) = mpsc::unbounded();

        handler.subscribe(kept_instance, kept_tx);
        handler.subscribe(removed_instance, removed_tx);

        let (first_bus, first_server_tx, mut first_client_rx) = MockEventBus::pair();

        let (first_result, ()) =
            tokio::join!(handler.broadcast_event_stream(first_bus), async move {
                let _ = first_client_rx.next().await.unwrap();
                let _ = first_client_rx.next().await.unwrap();

                drop(first_server_tx);
            });

        assert!(first_result.is_ok());

        assert_eq!(
            kept_rx.next().await,
            Some(HostBusEvent::HostLinkStateChange {
                state: HostLinkState::Disconnected,
            })
        );

        handler.unsubscribe(removed_instance);

        let (second_bus, second_server_tx, mut second_client_rx) = MockEventBus::pair();

        let (second_result, replayed_msg) =
            tokio::join!(handler.broadcast_event_stream(second_bus), async move {
                let msg = second_client_rx.next().await.unwrap();

                drop(second_server_tx);

                msg
            });

        assert!(second_result.is_ok());

        assert_eq!(
            replayed_msg,
            ClientMessage::Subscribe {
                instance_id: kept_instance,
            }
        );

        assert_eq!(
            kept_rx.next().await,
            Some(HostBusEvent::HostLinkStateChange {
                state: HostLinkState::Disconnected,
            })
        );
    }

    #[tokio::test]
    async fn rejects_concurrent_broadcast_event_stream() {
        let handler = PluginHostBridge::new(MockOutboundConnection::new());
        let instance_id = PluginInstanceId::from(Uuid::new_v4());
        let (tx, mut rx) = mpsc::unbounded();

        handler.subscribe(instance_id, tx);

        let (first_bus, first_server_tx, mut first_client_rx) = MockEventBus::pair();
        let (second_bus, _second_server_tx, _second_client_rx) = MockEventBus::pair();

        let (first_result, second_result) =
            tokio::join!(handler.broadcast_event_stream(first_bus), async {
                assert_eq!(
                    first_client_rx.next().await,
                    Some(ClientMessage::Subscribe { instance_id })
                );

                let second_result = handler.broadcast_event_stream(second_bus).await;

                first_server_tx
                    .unbounded_send(Ok(ServerMessage::Subscribed { instance_id }))
                    .unwrap();

                assert_eq!(
                    rx.next().await,
                    Some(HostBusEvent::HostLinkStateChange {
                        state: HostLinkState::Connected,
                    })
                );

                drop(first_server_tx);

                second_result
            });

        assert!(first_result.is_ok());

        assert!(matches!(
            second_result,
            Err(EventBusError::AlreadyConnected)
        ));

        assert_eq!(
            rx.next().await,
            Some(HostBusEvent::HostLinkStateChange {
                state: HostLinkState::Disconnected,
            })
        );
    }

    #[tokio::test]
    async fn replays_existing_subscriptions_before_live_subscription_updates() {
        let handler = PluginHostBridge::new(MockOutboundConnection::new());

        let existing_instance = PluginInstanceId::from(Uuid::new_v4());
        let live_instance = PluginInstanceId::from(Uuid::new_v4());

        let (existing_tx, _existing_rx) = mpsc::unbounded();
        let (live_tx, mut live_rx) = mpsc::unbounded();

        handler.subscribe(existing_instance, existing_tx);

        let (event_bus, server_tx, mut client_rx) = MockEventBus::pair();

        let (stream_result, received_messages) =
            tokio::join!(handler.broadcast_event_stream(event_bus), async {
                handler.unsubscribe(existing_instance);
                handler.subscribe(live_instance, live_tx);

                let first = client_rx.next().await.unwrap();
                let second = client_rx.next().await.unwrap();
                let third = client_rx.next().await.unwrap();

                let event = canopy_protocol::events::Event {
                    name: "updated".into(),
                    source: canopy_protocol::events::EventSource::PluginInstance {
                        instance_id: live_instance,
                    },
                    payload: json!({ "ok": true }),
                };

                server_tx
                    .unbounded_send(Ok(ServerMessage::Event(event.clone())))
                    .unwrap();

                assert_eq!(
                    live_rx.next().await,
                    Some(HostBusEvent::PluginEvent { event })
                );

                drop(server_tx);

                vec![first, second, third]
            });

        assert!(stream_result.is_ok());

        assert_eq!(
            received_messages,
            vec![
                ClientMessage::Subscribe {
                    instance_id: existing_instance,
                },
                ClientMessage::Unsubscribe {
                    instance_id: existing_instance,
                },
                ClientMessage::Subscribe {
                    instance_id: live_instance,
                },
            ]
        );
    }
}
