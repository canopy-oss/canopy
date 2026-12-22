//! Local broadcast fan-out registry for Redis Pub/Sub channels.

use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard},
};

use redis::{Msg, PushInfo, PushKind};
use tokio::sync::broadcast;

use crate::EventBusMessage;

use super::{RedisBusChannel, wire_message::WireMessage};

/// Thread-safe registry mapping subscribed Redis channels to local broadcast senders.
#[derive(Default)]
pub(super) struct ChannelMap(Mutex<HashMap<RedisBusChannel, broadcast::Sender<EventBusMessage>>>);

impl ChannelMap {
    pub(super) fn lock(
        &self,
    ) -> MutexGuard<'_, HashMap<RedisBusChannel, broadcast::Sender<EventBusMessage>>> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub(super) fn clear(&self) {
        self.lock().clear();
    }

    pub(super) fn handle_push(&self, push: PushInfo) {
        match push.kind {
            PushKind::Message => {
                let Some(message) = Msg::from_push_info(push) else {
                    return;
                };

                let channel_name = message.get_channel_name();

                let wire: WireMessage = match message.get_payload() {
                    Ok(wire) => wire,
                    Err(error) => {
                        tracing::warn!(
                            channel = %channel_name,
                            %error,
                            "ignoring malformed redis event bus message"
                        );

                        return;
                    }
                };

                if let Some(sender) = self.lock().get(channel_name) {
                    let _ = sender.send(wire.into());
                }
            }

            PushKind::Disconnection => {
                tracing::warn!("redis connection lost");

                self.clear();
            }

            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use canopy_protocol::{PluginInstanceId, TenantId};
    use redis::Value;
    use serde_json::json;
    use uuid::Uuid;

    use super::*;
    use crate::{Event, EventSource, PluginPolicy, redis::ChannelPrefix};

    fn sample_channel(id: u128) -> (RedisBusChannel, EventSource) {
        let tenant = TenantId::from(Uuid::from_u128(1));
        let source = EventSource::PluginInstance {
            instance_id: PluginInstanceId::from(Uuid::from_u128(id)),
        };
        let channel = RedisBusChannel::new(&ChannelPrefix::default(), tenant, source);

        (channel, source)
    }

    fn sample_message(source: EventSource, name: &str) -> EventBusMessage {
        EventBusMessage {
            event: Event {
                name: name.into(),
                source,
                payload: json!({ "ok": true }),
            },
            access: PluginPolicy::Public,
        }
    }

    fn message_push(channel: &RedisBusChannel, payload: Vec<u8>) -> PushInfo {
        PushInfo {
            kind: PushKind::Message,
            data: vec![
                Value::BulkString(channel.as_str().as_bytes().to_vec()),
                Value::BulkString(payload),
            ],
        }
    }

    #[test]
    fn delivers_valid_push_messages_to_matching_channel_only() {
        let map = ChannelMap::default();
        let (channel_a, source_a) = sample_channel(10);
        let (channel_b, source_b) = sample_channel(11);
        let (sender_a, mut rx_a) = broadcast::channel(8);
        let (sender_b, mut rx_b) = broadcast::channel(8);

        map.lock().insert(channel_a.clone(), sender_a);
        map.lock().insert(channel_b, sender_b);

        let expected = sample_message(source_a, "todo.created");
        let payload = Vec::try_from(WireMessage::from(expected.clone())).unwrap();

        map.handle_push(message_push(&channel_a, payload));

        assert_eq!(rx_a.try_recv().unwrap(), expected);
        assert!(rx_b.try_recv().is_err());

        let unknown_payload =
            Vec::try_from(WireMessage::from(sample_message(source_b, "ignored"))).unwrap();

        let (unknown_channel, _) = sample_channel(99);

        map.handle_push(message_push(&unknown_channel, unknown_payload));

        assert!(rx_a.try_recv().is_err());
        assert!(rx_b.try_recv().is_err());
    }

    #[test]
    fn ignores_malformed_push_messages_without_closing_channel() {
        let map = ChannelMap::default();
        let (channel, source) = sample_channel(10);
        let (sender, mut rx) = broadcast::channel(8);

        map.lock().insert(channel.clone(), sender);

        map.handle_push(message_push(&channel, b"not json".to_vec()));

        assert!(rx.try_recv().is_err());

        let expected = sample_message(source, "todo.after_bad_payload");
        let payload = Vec::try_from(WireMessage::from(expected.clone())).unwrap();

        map.handle_push(message_push(&channel, payload));

        assert_eq!(rx.try_recv().unwrap(), expected);
    }

    #[test]
    fn disconnection_push_clears_all_channels_and_closes_receivers() {
        let map = ChannelMap::default();
        let (channel, _) = sample_channel(10);
        let (sender, mut rx) = broadcast::channel(8);

        map.lock().insert(channel, sender);

        map.handle_push(PushInfo {
            kind: PushKind::Disconnection,
            data: vec![],
        });

        assert!(map.lock().is_empty());
        assert_eq!(rx.try_recv(), Err(broadcast::error::TryRecvError::Closed));
    }
}
