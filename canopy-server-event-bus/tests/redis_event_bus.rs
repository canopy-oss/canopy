mod common;

use std::{num::NonZeroUsize, time::Duration};

use canopy_protocol::{GroupId, LiveObjectId, PluginInstanceId, PluginPolicy, TenantId, UserId};
use canopy_server_event_bus::{
    ChannelPrefix, Event, EventBus, EventBusMessage, EventSource, LiveObjectBus,
    LiveObjectBusMessage, LiveObjectChannel, LiveObjectControlEvent, RedisBusChannel,
    RedisEventBus, RedisEventBusConfig, RedisLiveChannel, RedisLiveObjectBus, RedisUrl,
};
use futures::StreamExt;
use redis::{AsyncCommands, ToSingleRedisArg};
use serde_json::json;
use testcontainers::{
    ContainerAsync, GenericImage,
    core::{IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};
use tokio::time::{sleep, timeout};
use uuid::Uuid;

async fn redis_fixture() -> (RedisUrl, ContainerAsync<GenericImage>) {
    let container = GenericImage::new("redis", "7-alpine")
        .with_exposed_port(6379.tcp())
        .with_wait_for(WaitFor::message_on_stdout("Ready to accept connections"))
        .start()
        .await
        .expect("start Redis container (requires a running Docker daemon)");

    let host = container.get_host().await.unwrap();
    let port = container.get_host_port_ipv4(6379.tcp()).await.unwrap();
    let url = RedisUrl::new(format!("redis://{host}:{port}")).unwrap();

    timeout(Duration::from_secs(30), async {
        loop {
            if RedisEventBus::connect(RedisEventBusConfig::new(url.clone()))
                .await
                .is_ok()
            {
                break;
            }

            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("Redis startup timed out");

    (url, container)
}

async fn pubsub_subscriber_count<C: ToSingleRedisArg>(url: &RedisUrl, channel: &C) -> u64 {
    let client = redis::Client::open(url.as_str()).unwrap();
    let mut connection = client.get_multiplexed_async_connection().await.unwrap();

    let counts: Vec<(String, u64)> = redis::cmd("PUBSUB")
        .arg("NUMSUB")
        .arg(channel)
        .query_async(&mut connection)
        .await
        .unwrap();

    counts.into_iter().next().map_or(0, |(_, count)| count)
}

async fn kill_other_clients(url: &RedisUrl) {
    let client = redis::Client::open(url.as_str()).unwrap();
    let mut connection = client.get_multiplexed_async_connection().await.unwrap();

    let _: u64 = redis::cmd("CLIENT")
        .arg("KILL")
        .arg("TYPE")
        .arg("normal")
        .arg("SKIPME")
        .arg("yes")
        .query_async(&mut connection)
        .await
        .unwrap();

    let _: u64 = redis::cmd("CLIENT")
        .arg("KILL")
        .arg("TYPE")
        .arg("pubsub")
        .arg("SKIPME")
        .arg("yes")
        .query_async(&mut connection)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires Docker daemon for Redis container"]
async fn redis_full_event_bus_contract_and_assumptions() {
    let (url, _container) = redis_fixture().await;

    let bus = RedisEventBus::connect(RedisEventBusConfig::new(url.clone()))
        .await
        .unwrap();

    let live_bus = bus.live_object_bus();

    timeout(
        Duration::from_secs(5),
        common::delivers_events_to_matching_tenant_and_source(&bus),
    )
    .await
    .expect("delivers_events_to_matching_tenant_and_source timed out");

    timeout(
        Duration::from_secs(5),
        common::fans_out_events_to_multiple_subscribers(&bus),
    )
    .await
    .expect("fans_out_events_to_multiple_subscribers timed out");

    timeout(
        Duration::from_secs(5),
        common::isolates_tenants_and_sources(&bus),
    )
    .await
    .expect("isolates_tenants_and_sources timed out");

    timeout(
        Duration::from_secs(5),
        common::publishing_without_subscribers_succeeds(&bus),
    )
    .await
    .expect("publishing_without_subscribers_succeeds timed out");

    timeout(
        Duration::from_secs(5),
        common::dropping_one_subscriber_does_not_affect_other_subscribers(&bus),
    )
    .await
    .expect("dropping_one_subscriber_does_not_affect_other_subscribers timed out");

    timeout(
        Duration::from_secs(5),
        common::preserves_access_policies_and_payloads(&bus),
    )
    .await
    .expect("preserves_access_policies_and_payloads timed out");

    timeout(
        Duration::from_secs(5),
        common::resubscribing_after_dropping_last_subscriber_delivers_events(&bus),
    )
    .await
    .expect("resubscribing_after_dropping_last_subscriber_delivers_events timed out");

    timeout(
        Duration::from_secs(5),
        common::live_delivers_all_message_variants_and_binary_payloads(&live_bus),
    )
    .await
    .expect("live_delivers_all_message_variants_and_binary_payloads timed out");

    timeout(
        Duration::from_secs(5),
        common::live_fans_out_and_dropping_one_subscriber_preserves_others(&live_bus),
    )
    .await
    .expect("live_fans_out_and_dropping_one_subscriber_preserves_others timed out");

    timeout(
        Duration::from_secs(5),
        common::live_isolates_tenants_objects_and_channel_kinds(&live_bus),
    )
    .await
    .expect("live_isolates_tenants_objects_and_channel_kinds timed out");

    timeout(
        Duration::from_secs(5),
        common::live_publishing_without_subscribers_succeeds(&live_bus),
    )
    .await
    .expect("live_publishing_without_subscribers_succeeds timed out");

    timeout(
        Duration::from_secs(5),
        common::live_resubscribing_after_dropping_last_subscriber_delivers_messages(&live_bus),
    )
    .await
    .expect("live_resubscribing_after_dropping_last_subscriber_delivers_messages timed out");

    let small_bus = RedisEventBus::connect(RedisEventBusConfig {
        url: url.clone(),
        channel_prefix: ChannelPrefix::new(format!("canopy:lag:{}", Uuid::new_v4())).unwrap(),
        channel_capacity: NonZeroUsize::new(2).unwrap(),
    })
    .await
    .unwrap();

    let small_live_bus = small_bus.live_object_bus();

    timeout(
        Duration::from_secs(5),
        common::lagging_subscriber_reports_transport_failure(&small_bus),
    )
    .await
    .expect("lagging_subscriber_reports_transport_failure timed out");

    timeout(
        Duration::from_secs(5),
        common::live_presence_skips_lag_while_ops_and_control_report_transport_failure(
            &small_live_bus,
        ),
    )
    .await
    .expect("live_presence_skips_lag_while_ops_and_control_report_transport_failure timed out");

    shared_pubsub_multiplexes_events_and_live_objects(&url).await;
    cross_instance_delivery_and_policy_preservation(&url).await;
    live_cross_instance_delivery(&url).await;
    channel_prefix_isolation(&url).await;
    live_channel_prefix_isolation(&url).await;
    unsubscribe_cleanup_in_redis(&url).await;
    live_unsubscribe_cleanup_in_redis(&url).await;
    malformed_raw_redis_payloads_do_not_close_streams(&url).await;
    shared_connection_disconnect_closes_streams_and_recovers(&url).await;
}

async fn shared_pubsub_multiplexes_events_and_live_objects(url: &RedisUrl) {
    let event_bus = RedisEventBus::connect(RedisEventBusConfig {
        url: url.clone(),
        channel_prefix: ChannelPrefix::new(format!("canopy:shared:{}", Uuid::new_v4())).unwrap(),
        channel_capacity: NonZeroUsize::new(16).unwrap(),
    })
    .await
    .unwrap();

    let live_bus = event_bus.live_object_bus();
    let tenant = TenantId::from(Uuid::new_v4());
    let shared_uuid = Uuid::new_v4();

    let source = EventSource::PluginInstance {
        instance_id: PluginInstanceId::from(shared_uuid),
    };

    let object_id = LiveObjectId::from(shared_uuid);
    let ops = LiveObjectChannel::Ops(object_id);
    let presence = LiveObjectChannel::Presence(object_id);
    let control = LiveObjectChannel::Control(object_id);

    let mut event_stream = event_bus.subscribe(tenant, source).await.unwrap();
    let mut ops_stream = live_bus.subscribe(tenant, ops).await.unwrap();
    let mut presence_stream = live_bus.subscribe(tenant, presence).await.unwrap();
    let mut control_stream = live_bus.subscribe(tenant, control).await.unwrap();

    let expected_event = EventBusMessage {
        event: Event {
            name: "doc.saved".into(),
            source,
            payload: json!({ "ok": true }),
        },
        access: PluginPolicy::Public,
    };

    let expected_update = LiveObjectBusMessage::Update {
        origin_node_id: Uuid::new_v4(),
        origin_conn_id: 1,
        seq: 1,
        author_id: UserId::from(Uuid::new_v4()),
        payload: vec![0x00, 0x80, 0xfe, 0xff],
    };

    let expected_presence = LiveObjectBusMessage::Presence {
        origin_node_id: Uuid::new_v4(),
        origin_conn_id: 2,
        user_id: UserId::from(Uuid::new_v4()),
        client_id: 3,
        payload: vec![0xff, 0x00],
    };

    let expected_control = LiveObjectBusMessage::Control(LiveObjectControlEvent::AccessChanged);

    event_bus
        .publish(tenant, expected_event.clone())
        .await
        .unwrap();

    live_bus
        .publish(tenant, ops, expected_update.clone())
        .await
        .unwrap();

    live_bus
        .publish(tenant, presence, expected_presence.clone())
        .await
        .unwrap();

    live_bus
        .publish(tenant, control, expected_control.clone())
        .await
        .unwrap();

    assert_eq!(
        timeout(Duration::from_secs(5), event_stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        expected_event
    );

    assert_eq!(
        timeout(Duration::from_secs(5), ops_stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        expected_update
    );

    assert_eq!(
        timeout(Duration::from_secs(5), presence_stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        expected_presence
    );

    assert_eq!(
        timeout(Duration::from_secs(5), control_stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        expected_control
    );
}

async fn cross_instance_delivery_and_policy_preservation(url: &RedisUrl) {
    let publisher_bus = RedisEventBus::connect(RedisEventBusConfig::new(url.clone()))
        .await
        .unwrap();

    let subscriber_bus = RedisEventBus::connect(RedisEventBusConfig::new(url.clone()))
        .await
        .unwrap();

    let tenant = TenantId::from(Uuid::new_v4());

    let source = EventSource::PluginInstance {
        instance_id: PluginInstanceId::from(Uuid::new_v4()),
    };

    let mut stream = subscriber_bus.subscribe(tenant, source).await.unwrap();

    let expected = EventBusMessage {
        event: Event {
            name: "todo.assigned".into(),
            source,
            payload: json!({
                "id": "task-42",
                "tags": ["urgent", "backend"],
                "count": 3,
            }),
        },
        access: PluginPolicy::Membership {
            users: vec![UserId::from(Uuid::new_v4())],
            groups: vec![GroupId::from(Uuid::new_v4())],
        },
    };

    publisher_bus
        .publish(tenant, expected.clone())
        .await
        .unwrap();

    let received = timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("cross-instance event timed out")
        .unwrap()
        .unwrap();

    assert_eq!(received, expected);
}

async fn live_cross_instance_delivery(url: &RedisUrl) {
    let publisher_bus = RedisLiveObjectBus::connect(RedisEventBusConfig::new(url.clone()))
        .await
        .unwrap();

    let subscriber_bus = RedisLiveObjectBus::connect(RedisEventBusConfig::new(url.clone()))
        .await
        .unwrap();

    let tenant = TenantId::from(Uuid::new_v4());
    let object_id = LiveObjectId::from(Uuid::new_v4());
    let ops = LiveObjectChannel::Ops(object_id);
    let control = LiveObjectChannel::Control(object_id);

    let mut ops_stream = subscriber_bus.subscribe(tenant, ops).await.unwrap();
    let mut control_stream = subscriber_bus.subscribe(tenant, control).await.unwrap();

    let expected_update = LiveObjectBusMessage::Update {
        origin_node_id: Uuid::new_v4(),
        origin_conn_id: 99,
        seq: 17,
        author_id: UserId::from(Uuid::new_v4()),
        payload: vec![0x00, 0x0a, 0x0d, 0x80, 0xfe, 0xff],
    };

    let expected_control = LiveObjectBusMessage::Control(LiveObjectControlEvent::Compacted {
        snapshot_seq: 17,
        byte_size: 2048,
    });

    publisher_bus
        .publish(tenant, ops, expected_update.clone())
        .await
        .unwrap();

    publisher_bus
        .publish(tenant, control, expected_control.clone())
        .await
        .unwrap();

    assert_eq!(
        timeout(Duration::from_secs(5), ops_stream.next())
            .await
            .expect("cross-instance live update timed out")
            .unwrap()
            .unwrap(),
        expected_update
    );

    assert_eq!(
        timeout(Duration::from_secs(5), control_stream.next())
            .await
            .expect("cross-instance live control timed out")
            .unwrap()
            .unwrap(),
        expected_control
    );
}

async fn channel_prefix_isolation(url: &RedisUrl) {
    let bus_a = RedisEventBus::connect(RedisEventBusConfig {
        url: url.clone(),
        channel_prefix: ChannelPrefix::new("canopy:alpha").unwrap(),
        channel_capacity: NonZeroUsize::new(16).unwrap(),
    })
    .await
    .unwrap();

    let bus_b = RedisEventBus::connect(RedisEventBusConfig {
        url: url.clone(),
        channel_prefix: ChannelPrefix::new("canopy:beta").unwrap(),
        channel_capacity: NonZeroUsize::new(16).unwrap(),
    })
    .await
    .unwrap();

    let tenant = TenantId::from(Uuid::new_v4());

    let source = EventSource::PluginInstance {
        instance_id: PluginInstanceId::from(Uuid::new_v4()),
    };

    let mut stream = bus_a.subscribe(tenant, source).await.unwrap();

    let beta_message = EventBusMessage {
        event: Event {
            name: "todo.created".into(),
            source,
            payload: json!({ "prefix": "beta" }),
        },
        access: PluginPolicy::Public,
    };

    bus_b.publish(tenant, beta_message).await.unwrap();

    let alpha_sentinel = EventBusMessage {
        event: Event {
            name: "todo.created".into(),
            source,
            payload: json!({ "prefix": "alpha" }),
        },
        access: PluginPolicy::Public,
    };

    bus_a.publish(tenant, alpha_sentinel.clone()).await.unwrap();

    assert_eq!(
        timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("prefix isolation sentinel timed out")
            .unwrap()
            .unwrap(),
        alpha_sentinel
    );
}

async fn live_channel_prefix_isolation(url: &RedisUrl) {
    let bus_a = RedisLiveObjectBus::connect(RedisEventBusConfig {
        url: url.clone(),
        channel_prefix: ChannelPrefix::new("canopy:live-alpha").unwrap(),
        channel_capacity: NonZeroUsize::new(16).unwrap(),
    })
    .await
    .unwrap();

    let bus_b = RedisLiveObjectBus::connect(RedisEventBusConfig {
        url: url.clone(),
        channel_prefix: ChannelPrefix::new("canopy:live-beta").unwrap(),
        channel_capacity: NonZeroUsize::new(16).unwrap(),
    })
    .await
    .unwrap();

    let tenant = TenantId::from(Uuid::new_v4());
    let channel = LiveObjectChannel::Ops(LiveObjectId::from(Uuid::new_v4()));

    let mut stream = bus_a.subscribe(tenant, channel).await.unwrap();

    bus_b
        .publish(
            tenant,
            channel,
            LiveObjectBusMessage::Control(LiveObjectControlEvent::Deleted),
        )
        .await
        .unwrap();

    let sentinel = LiveObjectBusMessage::Control(LiveObjectControlEvent::AccessChanged);

    bus_a
        .publish(tenant, channel, sentinel.clone())
        .await
        .unwrap();

    assert_eq!(
        timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("live prefix isolation sentinel timed out")
            .unwrap()
            .unwrap(),
        sentinel
    );
}

async fn unsubscribe_cleanup_in_redis(url: &RedisUrl) {
    let prefix = ChannelPrefix::new(format!("canopy:cleanup:{}", Uuid::new_v4())).unwrap();

    let bus = RedisEventBus::connect(RedisEventBusConfig {
        url: url.clone(),
        channel_prefix: prefix.clone(),
        channel_capacity: NonZeroUsize::new(16).unwrap(),
    })
    .await
    .unwrap();

    let tenant = TenantId::from(Uuid::new_v4());
    let instance_id = PluginInstanceId::from(Uuid::new_v4());
    let source = EventSource::PluginInstance { instance_id };
    let redis_channel = RedisBusChannel::new(&prefix, tenant, source);

    let stream = bus.subscribe(tenant, source).await.unwrap();

    assert_eq!(pubsub_subscriber_count(url, &redis_channel).await, 1);

    drop(stream);

    timeout(Duration::from_secs(5), async {
        loop {
            if pubsub_subscriber_count(url, &redis_channel).await == 0 {
                break;
            }

            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("Redis channel was not unsubscribed after dropping last subscriber");
}

async fn live_unsubscribe_cleanup_in_redis(url: &RedisUrl) {
    let prefix = ChannelPrefix::new(format!("canopy:live-cleanup:{}", Uuid::new_v4())).unwrap();

    let bus = RedisLiveObjectBus::connect(RedisEventBusConfig {
        url: url.clone(),
        channel_prefix: prefix.clone(),
        channel_capacity: NonZeroUsize::new(16).unwrap(),
    })
    .await
    .unwrap();

    let tenant = TenantId::from(Uuid::new_v4());
    let object_id = LiveObjectId::from(Uuid::new_v4());
    let ops = LiveObjectChannel::Ops(object_id);
    let presence = LiveObjectChannel::Presence(object_id);
    let control = LiveObjectChannel::Control(object_id);

    let ops_redis = RedisLiveChannel::new(&prefix, tenant, ops);
    let presence_redis = RedisLiveChannel::new(&prefix, tenant, presence);
    let control_redis = RedisLiveChannel::new(&prefix, tenant, control);

    let ops_first = bus.subscribe(tenant, ops).await.unwrap();
    let ops_second = bus.subscribe(tenant, ops).await.unwrap();
    let presence_stream = bus.subscribe(tenant, presence).await.unwrap();
    let control_stream = bus.subscribe(tenant, control).await.unwrap();

    assert_eq!(pubsub_subscriber_count(url, &ops_redis).await, 1);
    assert_eq!(pubsub_subscriber_count(url, &presence_redis).await, 1);
    assert_eq!(pubsub_subscriber_count(url, &control_redis).await, 1);

    drop(ops_first);

    // Subscribe to a fresh barrier channel so the worker's FIFO queue drains `ops_first`'s unsubscribe.
    let barrier = bus
        .subscribe(
            tenant,
            LiveObjectChannel::Ops(LiveObjectId::from(Uuid::new_v4())),
        )
        .await
        .unwrap();

    assert_eq!(pubsub_subscriber_count(url, &ops_redis).await, 1);

    drop(barrier);
    drop(ops_second);
    drop(presence_stream);
    drop(control_stream);

    timeout(Duration::from_secs(5), async {
        loop {
            let ops_count = pubsub_subscriber_count(url, &ops_redis).await;
            let presence_count = pubsub_subscriber_count(url, &presence_redis).await;
            let control_count = pubsub_subscriber_count(url, &control_redis).await;

            if ops_count == 0 && presence_count == 0 && control_count == 0 {
                break;
            }

            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("Redis LiveObject channels were not unsubscribed after dropping last subscribers");
}

async fn malformed_raw_redis_payloads_do_not_close_streams(url: &RedisUrl) {
    let prefix = ChannelPrefix::new(format!("canopy:malformed:{}", Uuid::new_v4())).unwrap();

    let event_bus = RedisEventBus::connect(RedisEventBusConfig {
        url: url.clone(),
        channel_prefix: prefix.clone(),
        channel_capacity: NonZeroUsize::new(16).unwrap(),
    })
    .await
    .unwrap();

    let live_bus = event_bus.live_object_bus();
    let tenant = TenantId::from(Uuid::new_v4());

    let source = EventSource::PluginInstance {
        instance_id: PluginInstanceId::from(Uuid::new_v4()),
    };

    let ops = LiveObjectChannel::Ops(LiveObjectId::from(Uuid::new_v4()));

    let mut event_stream = event_bus.subscribe(tenant, source).await.unwrap();
    let mut live_stream = live_bus.subscribe(tenant, ops).await.unwrap();

    let client = redis::Client::open(url.as_str()).unwrap();
    let mut raw_conn = client.get_multiplexed_async_connection().await.unwrap();

    let event_channel = RedisBusChannel::new(&prefix, tenant, source);
    let live_channel = RedisLiveChannel::new(&prefix, tenant, ops);

    let _: usize = raw_conn
        .publish(&event_channel, b"\xff\xfe not json".as_slice())
        .await
        .unwrap();

    let _: usize = raw_conn
        .publish(&live_channel, &[0xffu8, 0xff, 0xff][..])
        .await
        .unwrap();

    let expected_event = EventBusMessage {
        event: Event {
            name: "todo.after_malformed".into(),
            source,
            payload: json!({ "ok": true }),
        },
        access: PluginPolicy::Public,
    };

    let expected_live = LiveObjectBusMessage::Update {
        origin_node_id: Uuid::new_v4(),
        origin_conn_id: 5,
        seq: 1,
        author_id: UserId::from(Uuid::new_v4()),
        payload: vec![1, 2, 3],
    };

    event_bus
        .publish(tenant, expected_event.clone())
        .await
        .unwrap();

    live_bus
        .publish(tenant, ops, expected_live.clone())
        .await
        .unwrap();

    assert_eq!(
        timeout(Duration::from_secs(5), event_stream.next())
            .await
            .expect("valid event after malformed payload timed out")
            .unwrap()
            .unwrap(),
        expected_event
    );

    assert_eq!(
        timeout(Duration::from_secs(5), live_stream.next())
            .await
            .expect("valid live message after malformed payload timed out")
            .unwrap()
            .unwrap(),
        expected_live
    );
}

async fn shared_connection_disconnect_closes_streams_and_recovers(url: &RedisUrl) {
    let event_bus = RedisEventBus::connect(RedisEventBusConfig {
        url: url.clone(),
        channel_prefix: ChannelPrefix::new(format!("canopy:disconnect:{}", Uuid::new_v4()))
            .unwrap(),
        channel_capacity: NonZeroUsize::new(16).unwrap(),
    })
    .await
    .unwrap();

    let live_bus = event_bus.live_object_bus();
    let tenant = TenantId::from(Uuid::new_v4());

    let source = EventSource::PluginInstance {
        instance_id: PluginInstanceId::from(Uuid::new_v4()),
    };

    let object_id = LiveObjectId::from(Uuid::new_v4());
    let ops = LiveObjectChannel::Ops(object_id);
    let presence = LiveObjectChannel::Presence(object_id);
    let control = LiveObjectChannel::Control(object_id);

    let mut event_stream = event_bus.subscribe(tenant, source).await.unwrap();
    let mut ops_stream = live_bus.subscribe(tenant, ops).await.unwrap();
    let mut presence_stream = live_bus.subscribe(tenant, presence).await.unwrap();
    let mut control_stream = live_bus.subscribe(tenant, control).await.unwrap();

    kill_other_clients(url).await;

    assert!(
        timeout(Duration::from_secs(5), event_stream.next())
            .await
            .expect("event disconnect timed out")
            .is_none()
    );

    assert!(
        timeout(Duration::from_secs(5), ops_stream.next())
            .await
            .expect("ops disconnect timed out")
            .is_none()
    );

    assert!(
        timeout(Duration::from_secs(5), presence_stream.next())
            .await
            .expect("presence disconnect timed out")
            .is_none()
    );

    assert!(
        timeout(Duration::from_secs(5), control_stream.next())
            .await
            .expect("control disconnect timed out")
            .is_none()
    );

    drop(event_stream);
    drop(ops_stream);
    drop(presence_stream);
    drop(control_stream);

    let mut recovered_event = timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(stream) = event_bus.subscribe(tenant, source).await {
                break stream;
            }

            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("re-subscribe event stream after disconnect timed out");

    let mut recovered_ops = timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(stream) = live_bus.subscribe(tenant, ops).await {
                break stream;
            }

            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("re-subscribe live ops stream after disconnect timed out");

    let expected_event = EventBusMessage {
        event: Event {
            name: "todo.recovered".into(),
            source,
            payload: json!({ "recovered": true }),
        },
        access: PluginPolicy::Public,
    };

    let expected_live = LiveObjectBusMessage::Update {
        origin_node_id: Uuid::new_v4(),
        origin_conn_id: 1,
        seq: 2,
        author_id: UserId::from(Uuid::new_v4()),
        payload: vec![0xca, 0xfe],
    };

    event_bus
        .publish(tenant, expected_event.clone())
        .await
        .unwrap();

    live_bus
        .publish(tenant, ops, expected_live.clone())
        .await
        .unwrap();

    assert_eq!(
        timeout(Duration::from_secs(5), recovered_event.next())
            .await
            .expect("recovered event timed out")
            .unwrap()
            .unwrap(),
        expected_event
    );

    assert_eq!(
        timeout(Duration::from_secs(5), recovered_ops.next())
            .await
            .expect("recovered live message timed out")
            .unwrap()
            .unwrap(),
        expected_live
    );
}
