use std::sync::Arc;

use canopy_protocol::{TenantId, UserId};
use canopy_server_event_bus::MockEventBus;
use canopy_server_repositories::{
    plugin::{AccessMode, InstanceAccess, MockPluginRepository},
    tenant::MockTenantRepository,
    users::MockUserRepository,
};
use futures::stream::unfold;
use mockall::{Sequence, predicate::eq};
use serde_json::json;
use tokio::sync::{Mutex, mpsc};
use uuid::Uuid;

use super::*;

fn mock_transport() -> (
    MockTransport,
    mpsc::UnboundedSender<Result<ClientMessage, TransportError>>,
    mpsc::UnboundedReceiver<ServerMessage>,
) {
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let (out_tx, out_rx) = mpsc::unbounded_channel();
    let in_rx = Arc::new(Mutex::new(in_rx));

    let mut transport = MockTransport::new();

    transport.expect_send().returning(move |message| {
        let result = out_tx.send(message).map_err(|_| TransportError::Closed);

        Box::pin(async move { result })
    });

    transport.expect_recv().returning(move || {
        let in_rx = in_rx.clone();

        Box::pin(async move { in_rx.lock().await.recv().await })
    });

    transport.expect_close().returning(|| Box::pin(async {}));

    (transport, in_tx, out_rx)
}

fn channel_stream() -> (
    mpsc::UnboundedSender<Result<EventBusMessage, EventStreamError>>,
    EventStream,
) {
    let (tx, rx) = mpsc::unbounded_channel();

    let stream = Box::pin(unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    }));

    (tx, stream)
}

fn user_id() -> UserId {
    Uuid::from_u128(2).into()
}

fn authorization() -> Arc<AuthorizationService> {
    let mut plugins = MockPluginRepository::new();

    plugins.expect_access_path().returning(|tenant, user, id| {
        assert_eq!(tenant, tenant_id());
        assert_eq!(user, user_id());

        Ok(vec![InstanceAccess {
            id,
            mode: AccessMode::Public,
            member: false,
        }])
    });

    Arc::new(AuthorizationService::new(
        Arc::new(MockUserRepository::new()),
        Arc::new(MockTenantRepository::new()),
        Arc::new(plugins),
    ))
}

fn tenant_id() -> TenantId {
    TenantId::from(Uuid::from_u128(1))
}

fn instance_id() -> PluginInstanceId {
    PluginInstanceId::from(Uuid::from_u128(10))
}

fn source(instance_id: PluginInstanceId) -> EventSource {
    EventSource::PluginInstance { instance_id }
}

fn event(instance_id: PluginInstanceId, name: &str) -> Event {
    Event {
        name: name.into(),
        source: source(instance_id),
        payload: json!({ "id": "a" }),
    }
}

#[tokio::test]
async fn subscribe_acks_delivers_events_and_unsubscribe_drops_stream() {
    let (events_tx, stream) = channel_stream();
    let mut bus = MockEventBus::new();

    bus.expect_subscribe()
        .with(eq(tenant_id()), eq(source(instance_id())))
        .once()
        .return_once(move |_, _| Ok(stream));

    let (transport, inbound, mut outbound) = mock_transport();
    let service = Arc::new(EventService::new(
        authorization(),
        Arc::new(bus),
        EventServiceConfig::default(),
    ));

    let session = tokio::spawn(async move {
        service
            .serve(
                &crate::authn::AuthenticatedPrincipal::session(
                    tenant_id(),
                    user_id(),
                    uuid::Uuid::nil(),
                ),
                transport,
            )
            .await;
    });

    inbound
        .send(Ok(ClientMessage::Subscribe {
            instance_id: instance_id(),
        }))
        .unwrap();

    assert_eq!(
        outbound.recv().await,
        Some(ServerMessage::Subscribed {
            instance_id: instance_id(),
        })
    );

    events_tx
        .send(Ok(EventBusMessage {
            event: event(instance_id(), "todo.created"),
            access: PluginPolicy::Public,
        }))
        .unwrap();

    assert_eq!(
        outbound.recv().await,
        Some(ServerMessage::Event(event(instance_id(), "todo.created")))
    );

    inbound
        .send(Ok(ClientMessage::Unsubscribe {
            instance_id: instance_id(),
        }))
        .unwrap();

    assert_eq!(
        outbound.recv().await,
        Some(ServerMessage::Unsubscribed {
            instance_id: instance_id(),
        })
    );

    assert!(events_tx.is_closed());

    drop(inbound);
    session.await.unwrap();
}

#[tokio::test]
async fn transport_error_ends_session() {
    let mut transport = MockTransport::new();

    transport
        .expect_recv()
        .once()
        .returning(|| Box::pin(async { Some(Err(TransportError::Closed)) }));

    EventService::new(
        authorization(),
        Arc::new(MockEventBus::new()),
        EventServiceConfig::default(),
    )
    .serve(
        &crate::authn::AuthenticatedPrincipal::session(tenant_id(), user_id(), uuid::Uuid::nil()),
        transport,
    )
    .await;
}

#[tokio::test]
async fn send_error_ends_session() {
    let mut bus = MockEventBus::new();

    bus.expect_subscribe()
        .with(eq(tenant_id()), eq(source(instance_id())))
        .once()
        .returning(|_, _| Ok(Box::pin(futures::stream::pending())));

    let mut sequence = Sequence::new();
    let mut transport = MockTransport::new();

    transport
        .expect_recv()
        .once()
        .in_sequence(&mut sequence)
        .returning(|| {
            Box::pin(async {
                Some(Ok(ClientMessage::Subscribe {
                    instance_id: instance_id(),
                }))
            })
        });

    transport
        .expect_send()
        .with(eq(ServerMessage::Subscribed {
            instance_id: instance_id(),
        }))
        .once()
        .in_sequence(&mut sequence)
        .returning(|_| Box::pin(async { Err(TransportError::Closed) }));

    EventService::new(
        authorization(),
        Arc::new(bus),
        EventServiceConfig::default(),
    )
    .serve(
        &crate::authn::AuthenticatedPrincipal::session(tenant_id(), user_id(), uuid::Uuid::nil()),
        transport,
    )
    .await;
}

#[tokio::test]
async fn failed_bus_subscription_closes_session() {
    let mut bus = MockEventBus::new();

    bus.expect_subscribe()
        .with(eq(tenant_id()), eq(source(instance_id())))
        .once()
        .returning(|_, _| {
            Err(EventBusError::InternalError(anyhow::anyhow!(
                "bus unavailable"
            )))
        });

    let mut sequence = Sequence::new();
    let mut transport = MockTransport::new();

    transport
        .expect_recv()
        .once()
        .in_sequence(&mut sequence)
        .returning(|| {
            Box::pin(async {
                Some(Ok(ClientMessage::Subscribe {
                    instance_id: instance_id(),
                }))
            })
        });

    transport
        .expect_close()
        .once()
        .in_sequence(&mut sequence)
        .returning(|| Box::pin(async {}));

    EventService::new(
        authorization(),
        Arc::new(bus),
        EventServiceConfig::default(),
    )
    .serve(
        &crate::authn::AuthenticatedPrincipal::session(tenant_id(), user_id(), uuid::Uuid::nil()),
        transport,
    )
    .await;
}

#[tokio::test]
async fn subscription_limit_returns_error_and_keeps_session_open() {
    let second_instance = PluginInstanceId::from(Uuid::from_u128(11));
    let mut bus = MockEventBus::new();

    bus.expect_subscribe()
        .with(eq(tenant_id()), eq(source(instance_id())))
        .once()
        .returning(|_, _| Ok(Box::pin(futures::stream::pending())));

    let mut sequence = Sequence::new();
    let mut transport = MockTransport::new();

    transport
        .expect_recv()
        .once()
        .in_sequence(&mut sequence)
        .returning(|| {
            Box::pin(async {
                Some(Ok(ClientMessage::Subscribe {
                    instance_id: instance_id(),
                }))
            })
        });

    transport
        .expect_send()
        .with(eq(ServerMessage::Subscribed {
            instance_id: instance_id(),
        }))
        .once()
        .in_sequence(&mut sequence)
        .returning(|_| Box::pin(async { Ok(()) }));

    transport
        .expect_recv()
        .once()
        .in_sequence(&mut sequence)
        .returning(move || {
            Box::pin(async move {
                Some(Ok(ClientMessage::Subscribe {
                    instance_id: second_instance,
                }))
            })
        });

    transport
        .expect_send()
        .with(eq(ServerMessage::Error {
            message: "subscription limit reached".into(),
        }))
        .once()
        .in_sequence(&mut sequence)
        .returning(|_| Box::pin(async { Ok(()) }));

    transport
        .expect_recv()
        .once()
        .in_sequence(&mut sequence)
        .returning(|| Box::pin(async { None }));

    EventService::new(
        authorization(),
        Arc::new(bus),
        EventServiceConfig {
            max_subscriptions: 1,
        },
    )
    .serve(
        &crate::authn::AuthenticatedPrincipal::session(tenant_id(), user_id(), uuid::Uuid::nil()),
        transport,
    )
    .await;
}

#[tokio::test]
async fn bus_stream_error_closes_session() {
    let mut bus = MockEventBus::new();

    bus.expect_subscribe()
        .with(eq(tenant_id()), eq(source(instance_id())))
        .once()
        .return_once(|_, _| {
            Ok(Box::pin(futures::stream::once(async {
                Err(EventStreamError::TransportFailure(anyhow::anyhow!(
                    "connection lost"
                )))
            })))
        });

    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel();
    let in_rx = Arc::new(Mutex::new(in_rx));

    let mut transport = MockTransport::new();

    transport.expect_send().returning(move |message| {
        let result = out_tx.send(message).map_err(|_| TransportError::Closed);

        Box::pin(async move { result })
    });

    transport.expect_recv().returning(move || {
        let in_rx = in_rx.clone();

        Box::pin(async move { in_rx.lock().await.recv().await })
    });

    transport
        .expect_close()
        .once()
        .returning(|| Box::pin(async {}));

    let service = Arc::new(EventService::new(
        authorization(),
        Arc::new(bus),
        EventServiceConfig::default(),
    ));

    let session = tokio::spawn(async move {
        service
            .serve(
                &crate::authn::AuthenticatedPrincipal::session(
                    tenant_id(),
                    user_id(),
                    uuid::Uuid::nil(),
                ),
                transport,
            )
            .await;
    });

    in_tx
        .send(Ok(ClientMessage::Subscribe {
            instance_id: instance_id(),
        }))
        .unwrap();

    assert_eq!(
        out_rx.recv().await,
        Some(ServerMessage::Subscribed {
            instance_id: instance_id(),
        })
    );

    session.await.unwrap();
}

#[tokio::test]
async fn bus_stream_disconnect_closes_session() {
    let mut bus = MockEventBus::new();

    bus.expect_subscribe()
        .with(eq(tenant_id()), eq(source(instance_id())))
        .once()
        .return_once(|_, _| Ok(Box::pin(futures::stream::empty())));

    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel();
    let in_rx = Arc::new(Mutex::new(in_rx));

    let mut transport = MockTransport::new();

    transport.expect_send().returning(move |message| {
        let result = out_tx.send(message).map_err(|_| TransportError::Closed);

        Box::pin(async move { result })
    });

    transport.expect_recv().returning(move || {
        let in_rx = in_rx.clone();

        Box::pin(async move { in_rx.lock().await.recv().await })
    });

    transport
        .expect_close()
        .once()
        .returning(|| Box::pin(async {}));

    let service = Arc::new(EventService::new(
        authorization(),
        Arc::new(bus),
        EventServiceConfig::default(),
    ));

    let session = tokio::spawn(async move {
        service
            .serve(
                &crate::authn::AuthenticatedPrincipal::session(
                    tenant_id(),
                    user_id(),
                    uuid::Uuid::nil(),
                ),
                transport,
            )
            .await;
    });

    in_tx
        .send(Ok(ClientMessage::Subscribe {
            instance_id: instance_id(),
        }))
        .unwrap();

    assert_eq!(
        out_rx.recv().await,
        Some(ServerMessage::Subscribed {
            instance_id: instance_id(),
        })
    );

    session.await.unwrap();
}

#[tokio::test]
async fn revocation_discards_queued_events_and_prevents_resubscription() {
    let mut plugins = MockPluginRepository::new();
    let mut allowed = true;

    plugins.expect_access_path().returning(move |_, _, id| {
        let member = std::mem::take(&mut allowed);

        Ok(vec![InstanceAccess {
            id,
            mode: AccessMode::Membership,
            member,
        }])
    });

    let (events, stream) = channel_stream();
    let mut bus = MockEventBus::new();

    bus.expect_subscribe()
        .once()
        .return_once(move |_, _| Ok(stream));

    let (transport, inbound, mut outbound) = mock_transport();

    let authz = Arc::new(AuthorizationService::new(
        Arc::new(MockUserRepository::new()),
        Arc::new(MockTenantRepository::new()),
        Arc::new(plugins),
    ));

    let service = EventService::new(authz, Arc::new(bus), EventServiceConfig::default());

    let session = tokio::spawn(async move {
        service
            .serve(
                &crate::authn::AuthenticatedPrincipal::session(
                    tenant_id(),
                    user_id(),
                    uuid::Uuid::nil(),
                ),
                transport,
            )
            .await;
    });

    let instance_id = instance_id();

    inbound
        .send(Ok(ClientMessage::Subscribe { instance_id }))
        .unwrap();

    assert_eq!(
        outbound.recv().await,
        Some(ServerMessage::Subscribed { instance_id })
    );

    events
        .send(Ok(EventBusMessage {
            event: event(instance_id, "secret"),
            access: PluginPolicy::Public,
        }))
        .unwrap();

    assert_eq!(
        outbound.recv().await,
        Some(ServerMessage::Unsubscribed { instance_id })
    );

    inbound
        .send(Ok(ClientMessage::Subscribe { instance_id }))
        .unwrap();

    assert_eq!(
        outbound.recv().await,
        Some(ServerMessage::Error {
            message: "subscription failed".into()
        })
    );

    drop(inbound);

    session.await.unwrap();
}

#[tokio::test]
async fn event_policy_drops_unauthorized_events_without_unsubscribing() {
    let (events, stream) = channel_stream();
    let mut bus = MockEventBus::new();

    bus.expect_subscribe()
        .once()
        .return_once(move |_, _| Ok(stream));

    let (transport, inbound, mut outbound) = mock_transport();

    let service = EventService::new(
        authorization(),
        Arc::new(bus),
        EventServiceConfig::default(),
    );

    let session = tokio::spawn(async move {
        service
            .serve(
                &crate::authn::AuthenticatedPrincipal::session(
                    tenant_id(),
                    user_id(),
                    uuid::Uuid::nil(),
                ),
                transport,
            )
            .await;
    });

    let instance_id = instance_id();
    let other_user = UserId::from(Uuid::from_u128(99));

    inbound
        .send(Ok(ClientMessage::Subscribe { instance_id }))
        .unwrap();

    assert_eq!(
        outbound.recv().await,
        Some(ServerMessage::Subscribed { instance_id })
    );

    events
        .send(Ok(EventBusMessage {
            event: event(instance_id, "hidden"),
            access: PluginPolicy::Membership {
                users: vec![other_user],
                groups: vec![],
            },
        }))
        .unwrap();

    events
        .send(Ok(EventBusMessage {
            event: event(instance_id, "visible"),
            access: PluginPolicy::Membership {
                users: vec![user_id()],
                groups: vec![],
            },
        }))
        .unwrap();

    assert_eq!(
        outbound.recv().await,
        Some(ServerMessage::Event(event(instance_id, "visible")))
    );

    drop(inbound);

    session.await.unwrap();
}
