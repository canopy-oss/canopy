use std::time::Duration;

use canopy_protocol::{GroupId, PluginInstanceId, PluginPolicy, TenantId, UserId};
use canopy_server_event_bus::{Event, EventBus, EventBusMessage, EventSource, EventStreamError};
use futures::StreamExt;
use serde_json::json;
use tokio::time::{sleep, timeout};
use uuid::Uuid;

fn tenant_a() -> TenantId {
    TenantId::from(Uuid::from_u128(1))
}

fn tenant_b() -> TenantId {
    TenantId::from(Uuid::from_u128(2))
}

fn source_a() -> EventSource {
    EventSource::PluginInstance {
        instance_id: PluginInstanceId::from(Uuid::from_u128(10)),
    }
}

fn source_b() -> EventSource {
    EventSource::PluginInstance {
        instance_id: PluginInstanceId::from(Uuid::from_u128(11)),
    }
}

fn sample_event(source: EventSource, name: &str) -> EventBusMessage {
    EventBusMessage {
        event: Event {
            name: name.into(),
            source,
            payload: json!({ "id": "a" }),
        },
        access: PluginPolicy::Public,
    }
}

pub async fn delivers_events_to_matching_tenant_and_source(bus: &dyn EventBus) {
    let mut stream = bus.subscribe(tenant_a(), source_a()).await.unwrap();
    let expected = sample_event(source_a(), "todo.created");

    bus.publish(tenant_a(), expected.clone()).await.unwrap();

    let received = stream.next().await.unwrap().unwrap();

    assert_eq!(received, expected);
}

pub async fn fans_out_events_to_multiple_subscribers(bus: &dyn EventBus) {
    let mut first = bus.subscribe(tenant_a(), source_a()).await.unwrap();
    let mut second = bus.subscribe(tenant_a(), source_a()).await.unwrap();
    let expected = sample_event(source_a(), "todo.created");

    bus.publish(tenant_a(), expected.clone()).await.unwrap();

    assert_eq!(first.next().await.unwrap().unwrap(), expected);
    assert_eq!(second.next().await.unwrap().unwrap(), expected);
}

pub async fn isolates_tenants_and_sources(bus: &dyn EventBus) {
    let mut stream = bus.subscribe(tenant_a(), source_a()).await.unwrap();

    bus.publish(tenant_b(), sample_event(source_a(), "todo.created"))
        .await
        .unwrap();

    bus.publish(tenant_a(), sample_event(source_b(), "todo.created"))
        .await
        .unwrap();

    assert!(
        timeout(Duration::from_millis(50), stream.next())
            .await
            .is_err()
    );
}

pub async fn publishing_without_subscribers_succeeds(bus: &dyn EventBus) {
    bus.publish(tenant_a(), sample_event(source_a(), "todo.created"))
        .await
        .unwrap();
}

pub async fn dropping_one_subscriber_does_not_affect_other_subscribers(bus: &dyn EventBus) {
    let first = bus.subscribe(tenant_a(), source_a()).await.unwrap();
    let mut second = bus.subscribe(tenant_a(), source_a()).await.unwrap();

    drop(first);

    let expected = sample_event(source_a(), "todo.updated");

    bus.publish(tenant_a(), expected.clone()).await.unwrap();

    assert_eq!(second.next().await.unwrap().unwrap(), expected);
}

pub async fn preserves_access_policies_and_payloads(bus: &dyn EventBus) {
    let mut stream = bus.subscribe(tenant_a(), source_a()).await.unwrap();

    let policies = [
        PluginPolicy::Inherited,
        PluginPolicy::Public,
        PluginPolicy::Membership {
            users: vec![UserId::from(Uuid::new_v4())],
            groups: vec![GroupId::from(Uuid::new_v4())],
        },
    ];

    for (index, policy) in policies.into_iter().enumerate() {
        let expected = EventBusMessage {
            event: Event {
                name: format!("todo.policy.{index}"),
                source: source_a(),
                payload: json!({
                    "index": index,
                    "tags": ["urgent", "backend"],
                    "nested": { "flag": true, "empty": null },
                }),
            },
            access: policy,
        };

        bus.publish(tenant_a(), expected.clone()).await.unwrap();

        let received = stream.next().await.unwrap().unwrap();

        assert_eq!(received, expected);
    }
}

pub async fn resubscribing_after_dropping_last_subscriber_delivers_events(bus: &dyn EventBus) {
    let first = bus.subscribe(tenant_a(), source_a()).await.unwrap();

    drop(first);

    let mut second = bus.subscribe(tenant_a(), source_a()).await.unwrap();
    let expected = sample_event(source_a(), "todo.resubscribed");

    bus.publish(tenant_a(), expected.clone()).await.unwrap();

    assert_eq!(second.next().await.unwrap().unwrap(), expected);
}

/// Requires a bus configured with a small channel capacity (e.g. 2).
pub async fn lagging_subscriber_reports_transport_failure(bus: &dyn EventBus) {
    let mut stream = bus.subscribe(tenant_a(), source_a()).await.unwrap();

    for index in 0..8 {
        bus.publish(
            tenant_a(),
            EventBusMessage {
                event: Event {
                    name: "todo.created".into(),
                    source: source_a(),
                    payload: json!({ "index": index }),
                },
                access: PluginPolicy::Public,
            },
        )
        .await
        .unwrap();
    }

    sleep(Duration::from_millis(100)).await;

    let item = stream.next().await.unwrap();

    assert!(
        matches!(item, Err(EventStreamError::TransportFailure(_))),
        "expected EventStreamError::TransportFailure, got {item:?}"
    );
}
