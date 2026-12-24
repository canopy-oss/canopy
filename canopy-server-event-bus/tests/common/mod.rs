use canopy_protocol::{GroupId, LiveObjectId, PluginInstanceId, PluginPolicy, TenantId, UserId};
use canopy_server_event_bus::{
    Event, EventBus, EventBusMessage, EventSource, EventStreamError, LiveObjectBus,
    LiveObjectBusMessage, LiveObjectChannel, LiveObjectControlEvent,
};
use futures::StreamExt;
use serde_json::json;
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

fn object_a() -> LiveObjectId {
    LiveObjectId::from(Uuid::from_u128(100))
}

fn object_b() -> LiveObjectId {
    LiveObjectId::from(Uuid::from_u128(101))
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

fn sample_live_update(seq: u64, payload: Vec<u8>) -> LiveObjectBusMessage {
    LiveObjectBusMessage::Update {
        origin_node_id: Uuid::from_u128(50),
        origin_conn_id: 7,
        seq,
        author_id: UserId::from(Uuid::from_u128(60)),
        payload,
    }
}

fn sample_live_presence(client_id: u64, payload: Vec<u8>) -> LiveObjectBusMessage {
    LiveObjectBusMessage::Presence {
        origin_node_id: Uuid::from_u128(51),
        origin_conn_id: 8,
        user_id: UserId::from(Uuid::from_u128(61)),
        client_id,
        payload,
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

    bus.publish(tenant_b(), sample_event(source_a(), "wrong.tenant"))
        .await
        .unwrap();

    bus.publish(tenant_a(), sample_event(source_b(), "wrong.source"))
        .await
        .unwrap();

    let sentinel = sample_event(source_a(), "matching.sentinel");

    bus.publish(tenant_a(), sentinel.clone()).await.unwrap();

    assert_eq!(stream.next().await.unwrap().unwrap(), sentinel);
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

    // Drain any queued asynchronous unsubscribe before publishing.
    let barrier = bus.subscribe(tenant_a(), source_b()).await.unwrap();

    drop(barrier);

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
    let mut sentinel_stream = bus.subscribe(tenant_a(), source_b()).await.unwrap();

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

    let sentinel = sample_event(source_b(), "lag.barrier");

    bus.publish(tenant_a(), sentinel.clone()).await.unwrap();

    assert_eq!(sentinel_stream.next().await.unwrap().unwrap(), sentinel);

    let item = stream.next().await.unwrap();

    assert!(
        matches!(item, Err(EventStreamError::TransportFailure(_))),
        "expected EventStreamError::TransportFailure, got {item:?}"
    );
}

pub async fn live_delivers_all_message_variants_and_binary_payloads(bus: &dyn LiveObjectBus) {
    let ops = LiveObjectChannel::Ops(object_a());
    let presence = LiveObjectChannel::Presence(object_a());
    let control = LiveObjectChannel::Control(object_a());

    let mut ops_stream = bus.subscribe(tenant_a(), ops).await.unwrap();
    let mut presence_stream = bus.subscribe(tenant_a(), presence).await.unwrap();
    let mut control_stream = bus.subscribe(tenant_a(), control).await.unwrap();

    let update_msg = sample_live_update(1, vec![0x00, 0x01, 0x7f, 0x80, 0xfe, 0xff]);
    let presence_msg = sample_live_presence(99, vec![0xff, 0x00, 0xaa]);

    let control_msgs = [
        LiveObjectBusMessage::Control(LiveObjectControlEvent::AccessChanged),
        LiveObjectBusMessage::Control(LiveObjectControlEvent::Deleted),
        LiveObjectBusMessage::Control(LiveObjectControlEvent::Compacted {
            snapshot_seq: 42,
            byte_size: 1024,
        }),
    ];

    bus.publish(tenant_a(), ops, update_msg.clone())
        .await
        .unwrap();

    bus.publish(tenant_a(), presence, presence_msg.clone())
        .await
        .unwrap();

    for message in &control_msgs {
        bus.publish(tenant_a(), control, message.clone())
            .await
            .unwrap();
    }

    assert_eq!(ops_stream.next().await.unwrap().unwrap(), update_msg);
    assert_eq!(presence_stream.next().await.unwrap().unwrap(), presence_msg);

    for expected in control_msgs {
        assert_eq!(control_stream.next().await.unwrap().unwrap(), expected);
    }
}

pub async fn live_fans_out_and_dropping_one_subscriber_preserves_others(bus: &dyn LiveObjectBus) {
    let ops = LiveObjectChannel::Ops(object_a());

    let mut first = bus.subscribe(tenant_a(), ops).await.unwrap();
    let mut second = bus.subscribe(tenant_a(), ops).await.unwrap();

    let msg_one = sample_live_update(1, vec![1, 2, 3]);

    bus.publish(tenant_a(), ops, msg_one.clone()).await.unwrap();

    assert_eq!(first.next().await.unwrap().unwrap(), msg_one);
    assert_eq!(second.next().await.unwrap().unwrap(), msg_one);

    drop(first);

    // Drain any queued asynchronous unsubscribe before publishing.
    let barrier = bus
        .subscribe(tenant_a(), LiveObjectChannel::Ops(object_b()))
        .await
        .unwrap();

    drop(barrier);

    let msg_two = sample_live_update(2, vec![4, 5, 6]);

    bus.publish(tenant_a(), ops, msg_two.clone()).await.unwrap();

    assert_eq!(second.next().await.unwrap().unwrap(), msg_two);
}

pub async fn live_isolates_tenants_objects_and_channel_kinds(bus: &dyn LiveObjectBus) {
    let ops_a = LiveObjectChannel::Ops(object_a());
    let mut stream = bus.subscribe(tenant_a(), ops_a).await.unwrap();

    bus.publish(tenant_b(), ops_a, sample_live_update(1, vec![1]))
        .await
        .unwrap();

    bus.publish(
        tenant_a(),
        LiveObjectChannel::Ops(object_b()),
        sample_live_update(2, vec![2]),
    )
    .await
    .unwrap();

    bus.publish(
        tenant_a(),
        LiveObjectChannel::Presence(object_a()),
        sample_live_presence(1, vec![3]),
    )
    .await
    .unwrap();

    bus.publish(
        tenant_a(),
        LiveObjectChannel::Control(object_a()),
        LiveObjectBusMessage::Control(LiveObjectControlEvent::AccessChanged),
    )
    .await
    .unwrap();

    let sentinel = sample_live_update(99, vec![0xab, 0xcd]);

    bus.publish(tenant_a(), ops_a, sentinel.clone())
        .await
        .unwrap();

    assert_eq!(stream.next().await.unwrap().unwrap(), sentinel);
}

pub async fn live_publishing_without_subscribers_succeeds(bus: &dyn LiveObjectBus) {
    bus.publish(
        tenant_a(),
        LiveObjectChannel::Ops(object_a()),
        sample_live_update(1, vec![1]),
    )
    .await
    .unwrap();

    bus.publish(
        tenant_a(),
        LiveObjectChannel::Presence(object_a()),
        sample_live_presence(1, vec![2]),
    )
    .await
    .unwrap();

    bus.publish(
        tenant_a(),
        LiveObjectChannel::Control(object_a()),
        LiveObjectBusMessage::Control(LiveObjectControlEvent::Deleted),
    )
    .await
    .unwrap();
}

pub async fn live_resubscribing_after_dropping_last_subscriber_delivers_messages(
    bus: &dyn LiveObjectBus,
) {
    let ops = LiveObjectChannel::Ops(object_a());
    let first = bus.subscribe(tenant_a(), ops).await.unwrap();

    drop(first);

    let mut second = bus.subscribe(tenant_a(), ops).await.unwrap();
    let expected = sample_live_update(10, vec![0xde, 0xad, 0xbe, 0xef]);

    bus.publish(tenant_a(), ops, expected.clone())
        .await
        .unwrap();

    assert_eq!(second.next().await.unwrap().unwrap(), expected);
}

/// Requires a bus configured with a small channel capacity (e.g. 2).
pub async fn live_presence_skips_lag_while_ops_and_control_report_transport_failure(
    bus: &dyn LiveObjectBus,
) {
    let ops = LiveObjectChannel::Ops(object_a());
    let presence = LiveObjectChannel::Presence(object_a());
    let control = LiveObjectChannel::Control(object_a());
    let barrier = LiveObjectChannel::Ops(object_b());

    let mut ops_stream = bus.subscribe(tenant_a(), ops).await.unwrap();
    let mut presence_stream = bus.subscribe(tenant_a(), presence).await.unwrap();
    let mut control_stream = bus.subscribe(tenant_a(), control).await.unwrap();
    let mut barrier_stream = bus.subscribe(tenant_a(), barrier).await.unwrap();

    for index in 0..8u64 {
        bus.publish(
            tenant_a(),
            ops,
            sample_live_update(index, vec![index as u8]),
        )
        .await
        .unwrap();

        bus.publish(
            tenant_a(),
            presence,
            sample_live_presence(index, vec![index as u8]),
        )
        .await
        .unwrap();

        bus.publish(
            tenant_a(),
            control,
            LiveObjectBusMessage::Control(LiveObjectControlEvent::Compacted {
                snapshot_seq: index,
                byte_size: index * 10,
            }),
        )
        .await
        .unwrap();
    }

    let sentinel = sample_live_update(999, vec![0xff]);

    bus.publish(tenant_a(), barrier, sentinel.clone())
        .await
        .unwrap();

    assert_eq!(barrier_stream.next().await.unwrap().unwrap(), sentinel);

    let ops_item = ops_stream.next().await.unwrap();

    assert!(
        matches!(ops_item, Err(EventStreamError::TransportFailure(_))),
        "expected Ops lag TransportFailure, got {ops_item:?}"
    );

    let control_item = control_stream.next().await.unwrap();

    assert!(
        matches!(control_item, Err(EventStreamError::TransportFailure(_))),
        "expected Control lag TransportFailure, got {control_item:?}"
    );

    let first_presence = presence_stream.next().await.unwrap().unwrap();
    let second_presence = presence_stream.next().await.unwrap().unwrap();

    assert_eq!(first_presence, sample_live_presence(6, vec![6]));
    assert_eq!(second_presence, sample_live_presence(7, vec![7]));
}
