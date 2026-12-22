mod common;

use std::{num::NonZeroUsize, time::Duration};

use canopy_protocol::{GroupId, PluginInstanceId, PluginPolicy, TenantId, UserId};
use canopy_server_event_bus::{
    ChannelPrefix, Event, EventBus, EventBusMessage, EventSource, RedisBusChannel, RedisEventBus,
    RedisEventBusConfig, RedisUrl,
};
use futures::StreamExt;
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

async fn pubsub_subscriber_count(url: &RedisUrl, channel: &RedisBusChannel) -> u64 {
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

    let small_bus = RedisEventBus::connect(RedisEventBusConfig {
        url: url.clone(),
        channel_prefix: ChannelPrefix::new(format!("canopy:lag:{}", Uuid::new_v4())).unwrap(),
        channel_capacity: NonZeroUsize::new(2).unwrap(),
    })
    .await
    .unwrap();

    timeout(
        Duration::from_secs(5),
        common::lagging_subscriber_reports_transport_failure(&small_bus),
    )
    .await
    .expect("lagging_subscriber_reports_transport_failure timed out");

    cross_instance_delivery_and_policy_preservation(&url).await;
    channel_prefix_isolation(&url).await;
    unsubscribe_cleanup_in_redis(&url).await;
    pubsub_disconnect_closes_stream_and_recovers(&url).await;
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

    let message = EventBusMessage {
        event: Event {
            name: "todo.created".into(),
            source,
            payload: json!({ "prefix": "beta" }),
        },
        access: PluginPolicy::Public,
    };

    bus_b.publish(tenant, message).await.unwrap();

    assert!(
        timeout(Duration::from_millis(100), stream.next())
            .await
            .is_err()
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

async fn pubsub_disconnect_closes_stream_and_recovers(url: &RedisUrl) {
    let bus = RedisEventBus::connect(RedisEventBusConfig {
        url: url.clone(),
        channel_prefix: ChannelPrefix::new(format!("canopy:disconnect:{}", Uuid::new_v4()))
            .unwrap(),
        channel_capacity: NonZeroUsize::new(16).unwrap(),
    })
    .await
    .unwrap();

    let tenant = TenantId::from(Uuid::new_v4());

    let source = EventSource::PluginInstance {
        instance_id: PluginInstanceId::from(Uuid::new_v4()),
    };

    let mut stream = bus.subscribe(tenant, source).await.unwrap();

    kill_other_clients(url).await;

    let disconnected = timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("disconnect notification timed out");

    assert!(
        disconnected.is_none(),
        "expected closed stream on disconnect, got {disconnected:?}"
    );

    drop(stream);

    let mut recovered = timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(stream) = bus.subscribe(tenant, source).await {
                break stream;
            }

            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("re-subscribe after disconnect timed out");

    let expected = EventBusMessage {
        event: Event {
            name: "todo.recovered".into(),
            source,
            payload: json!({ "recovered": true }),
        },
        access: PluginPolicy::Public,
    };

    bus.publish(tenant, expected.clone()).await.unwrap();

    let received = timeout(Duration::from_secs(5), recovered.next())
        .await
        .expect("recovered event timed out")
        .unwrap()
        .unwrap();

    assert_eq!(received, expected);
}
