//! In-process [`EventBus`] and [`LiveObjectBus`] adapters.

mod bus;

use std::num::NonZeroUsize;

use async_trait::async_trait;
use canopy_protocol::TenantId;
use serde::{Deserialize, Serialize};

use crate::{
    EventBus, EventBusError, EventBusMessage, EventSource, EventStream, LiveObjectBus,
    LiveObjectBusError, LiveObjectBusMessage, LiveObjectChannel, LiveObjectStream,
};

use bus::LocalBus;

/// Default local buffer capacity per subscribed channel.
pub const DEFAULT_CHANNEL_CAPACITY: NonZeroUsize = NonZeroUsize::new(256).unwrap();

/// Configuration for [`LocalEventBus`] and [`LocalLiveObjectBus`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct InMemoryEventBusConfig {
    pub channel_capacity: NonZeroUsize,
}

impl Default for InMemoryEventBusConfig {
    fn default() -> Self {
        Self {
            channel_capacity: DEFAULT_CHANNEL_CAPACITY,
        }
    }
}

/// In-process [`EventBus`] backed by per-`(TenantId, EventSource)` broadcast channels.
#[derive(Clone)]
pub struct LocalEventBus {
    bus: LocalBus<(TenantId, EventSource), EventBusMessage>,
}

impl LocalEventBus {
    /// Creates a [`LocalEventBus`] with the configured per-channel buffer capacity.
    pub fn new(config: InMemoryEventBusConfig) -> Self {
        Self {
            bus: LocalBus::new(config.channel_capacity),
        }
    }

    #[cfg(test)]
    fn channel_count(&self) -> usize {
        self.bus.channel_count()
    }
}

impl Default for LocalEventBus {
    fn default() -> Self {
        Self::new(InMemoryEventBusConfig::default())
    }
}

#[async_trait]
impl EventBus for LocalEventBus {
    async fn publish(
        &self,
        tenant_id: TenantId,
        event: EventBusMessage,
    ) -> Result<(), EventBusError> {
        let key = (tenant_id, event.event.source);

        self.bus.publish(&key, event);

        Ok(())
    }

    async fn subscribe(
        &self,
        tenant_id: TenantId,
        source: EventSource,
    ) -> Result<EventStream, EventBusError> {
        Ok(Box::pin(self.bus.subscribe((tenant_id, source), false)))
    }
}

/// In-process [`LiveObjectBus`] backed by per-`(TenantId, LiveObjectChannel)` broadcast channels.
#[derive(Clone)]
pub struct LocalLiveObjectBus {
    bus: LocalBus<(TenantId, LiveObjectChannel), LiveObjectBusMessage>,
}

impl LocalLiveObjectBus {
    /// Creates a [`LocalLiveObjectBus`] with the configured per-channel buffer capacity.
    pub fn new(config: InMemoryEventBusConfig) -> Self {
        Self {
            bus: LocalBus::new(config.channel_capacity),
        }
    }

    #[cfg(test)]
    fn channel_count(&self) -> usize {
        self.bus.channel_count()
    }
}

impl Default for LocalLiveObjectBus {
    fn default() -> Self {
        Self::new(InMemoryEventBusConfig::default())
    }
}

#[async_trait]
impl LiveObjectBus for LocalLiveObjectBus {
    async fn publish(
        &self,
        tenant_id: TenantId,
        channel: LiveObjectChannel,
        message: LiveObjectBusMessage,
    ) -> Result<(), LiveObjectBusError> {
        let key = (tenant_id, channel);

        self.bus.publish(&key, message);

        Ok(())
    }

    async fn subscribe(
        &self,
        tenant_id: TenantId,
        channel: LiveObjectChannel,
    ) -> Result<LiveObjectStream, LiveObjectBusError> {
        let ignore_lagged = matches!(channel, LiveObjectChannel::Presence(_));

        Ok(Box::pin(
            self.bus.subscribe((tenant_id, channel), ignore_lagged),
        ))
    }
}

#[cfg(test)]
mod tests {
    use canopy_protocol::{LiveObjectId, PluginInstanceId, UserId};
    use futures::StreamExt;
    use serde_json::json;
    use uuid::Uuid;

    use super::*;
    use crate::EventStreamError;

    fn tenant_id() -> TenantId {
        TenantId::from(Uuid::from_u128(1))
    }

    fn source() -> EventSource {
        EventSource::PluginInstance {
            instance_id: PluginInstanceId::from(Uuid::from_u128(10)),
        }
    }

    fn event(index: usize) -> EventBusMessage {
        EventBusMessage {
            event: crate::Event {
                name: "todo.created".into(),
                source: source(),
                payload: json!({ "index": index }),
            },
            access: crate::PluginPolicy::Public,
        }
    }

    fn small_config() -> InMemoryEventBusConfig {
        InMemoryEventBusConfig {
            channel_capacity: NonZeroUsize::new(2).unwrap(),
        }
    }

    #[test]
    fn config_rejects_zero_capacity_and_defaults_to_default_capacity() {
        let default: InMemoryEventBusConfig = serde_json::from_str("{}").unwrap();

        assert_eq!(default.channel_capacity, DEFAULT_CHANNEL_CAPACITY);

        assert!(
            serde_json::from_str::<InMemoryEventBusConfig>(r#"{"channel_capacity":0}"#).is_err()
        );
    }

    #[tokio::test]
    async fn publish_without_subscribers_does_not_allocate_channels() {
        let bus = LocalEventBus::default();

        bus.publish(tenant_id(), event(0)).await.unwrap();

        assert_eq!(bus.channel_count(), 0);
    }

    #[tokio::test]
    async fn dropping_last_subscriber_prunes_channel() {
        let bus = LocalEventBus::default();
        let first = bus.subscribe(tenant_id(), source()).await.unwrap();
        let second = bus.subscribe(tenant_id(), source()).await.unwrap();

        assert_eq!(bus.channel_count(), 1);

        drop(first);

        assert_eq!(bus.channel_count(), 1);

        drop(second);

        assert_eq!(bus.channel_count(), 0);
    }

    #[tokio::test]
    async fn lagging_subscriber_reports_lagged_error() {
        let bus = LocalEventBus::new(small_config());

        let mut stream = bus.subscribe(tenant_id(), source()).await.unwrap();

        for index in 0..=2 {
            bus.publish(tenant_id(), event(index)).await.unwrap();
        }

        assert!(matches!(
            stream.next().await,
            Some(Err(EventStreamError::TransportFailure(_)))
        ));
    }

    #[tokio::test]
    async fn live_object_presence_skips_lagged_bursts_without_closing() {
        let bus = LocalLiveObjectBus::new(small_config());
        let object_id = LiveObjectId::from(Uuid::from_u128(7));
        let channel = LiveObjectChannel::Presence(object_id);

        let mut stream = bus.subscribe(tenant_id(), channel).await.unwrap();

        for i in 0..5u8 {
            bus.publish(
                tenant_id(),
                channel,
                LiveObjectBusMessage::Presence {
                    origin_node_id: Uuid::from_u128(1),
                    origin_conn_id: 1,
                    user_id: UserId::from(Uuid::from_u128(2)),
                    client_id: 3,
                    payload: vec![i],
                },
            )
            .await
            .unwrap();
        }

        let next = stream.next().await.unwrap().unwrap();

        assert!(matches!(
            next,
            LiveObjectBusMessage::Presence { payload, .. } if payload == vec![3]
        ));

        drop(stream);

        assert_eq!(bus.channel_count(), 0);
    }

    #[tokio::test]
    async fn live_object_ops_and_control_report_lag_and_isolate_tenants() {
        let bus = LocalLiveObjectBus::new(small_config());
        let object_id = LiveObjectId::from(Uuid::from_u128(9));
        let ops_channel = LiveObjectChannel::Ops(object_id);
        let control_channel = LiveObjectChannel::Control(object_id);
        let other_tenant = TenantId::from(Uuid::from_u128(2));

        let mut ops_stream = bus.subscribe(tenant_id(), ops_channel).await.unwrap();
        let mut control_stream = bus.subscribe(tenant_id(), control_channel).await.unwrap();
        let mut other_stream = bus.subscribe(other_tenant, ops_channel).await.unwrap();

        for seq in 1..=4u64 {
            bus.publish(
                tenant_id(),
                ops_channel,
                LiveObjectBusMessage::Update {
                    origin_node_id: Uuid::from_u128(1),
                    origin_conn_id: 1,
                    seq,
                    author_id: UserId::from(Uuid::from_u128(2)),
                    payload: vec![seq as u8],
                },
            )
            .await
            .unwrap();
        }

        assert!(matches!(
            ops_stream.next().await,
            Some(Err(EventStreamError::TransportFailure(_)))
        ));

        for seq in 1..=4u64 {
            bus.publish(
                tenant_id(),
                control_channel,
                LiveObjectBusMessage::Control(crate::LiveObjectControlEvent::Compacted {
                    snapshot_seq: seq,
                    byte_size: seq * 16,
                }),
            )
            .await
            .unwrap();
        }

        assert!(matches!(
            control_stream.next().await,
            Some(Err(EventStreamError::TransportFailure(_)))
        ));

        let expected = LiveObjectBusMessage::Update {
            origin_node_id: Uuid::from_u128(3),
            origin_conn_id: 2,
            seq: 1,
            author_id: UserId::from(Uuid::from_u128(4)),
            payload: vec![0xaa, 0xbb],
        };

        bus.publish(other_tenant, ops_channel, expected.clone())
            .await
            .unwrap();

        assert_eq!(other_stream.next().await.unwrap().unwrap(), expected);

        drop(ops_stream);
        drop(control_stream);
        drop(other_stream);

        assert_eq!(bus.channel_count(), 0);
    }
}
