//! Local broadcast fan-out registry for Redis Pub/Sub channels.

use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard},
};

use redis::{PushInfo, PushKind, Value};
use tokio::sync::broadcast;

use crate::{EventBusMessage, LiveObjectBusMessage};

use super::wire_message::{LiveWireMessage, WireMessage};

/// Typed broadcast sender stored for an active Redis Pub/Sub channel.
#[derive(Clone)]
pub(super) enum ChannelSender {
    Event(broadcast::Sender<EventBusMessage>),
    Live(broadcast::Sender<LiveObjectBusMessage>),
}

impl ChannelSender {
    pub(super) fn receiver_count(&self) -> usize {
        match self {
            Self::Event(sender) => sender.receiver_count(),
            Self::Live(sender) => sender.receiver_count(),
        }
    }
}

#[derive(Default)]
pub(super) struct ChannelMapState {
    pub(super) generation: u64,
    pub(super) channels: HashMap<String, ChannelSender>,
}

/// Thread-safe registry mapping subscribed Redis channel names to local broadcast senders.
#[derive(Default)]
pub(super) struct ChannelMap(Mutex<ChannelMapState>);

impl ChannelMap {
    pub(super) fn lock(&self) -> MutexGuard<'_, ChannelMapState> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.lock().channels.len()
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.lock().channels.is_empty()
    }

    pub(super) fn handle_push(&self, push: PushInfo) {
        match push.kind {
            PushKind::Message => {
                let [channel_val, payload_val] = push.data.as_slice() else {
                    tracing::warn!("ignoring malformed redis pub/sub push frame");

                    return;
                };

                let channel_name = match channel_val {
                    Value::BulkString(bytes) => match std::str::from_utf8(bytes) {
                        Ok(name) => name,
                        Err(error) => {
                            tracing::warn!(%error, "ignoring non-utf8 redis pub/sub channel name");

                            return;
                        }
                    },
                    Value::SimpleString(name) => name.as_str(),
                    other => {
                        tracing::warn!(
                            value = ?other,
                            "ignoring non-string redis pub/sub channel name"
                        );

                        return;
                    }
                };

                let payload_bytes = match payload_val {
                    Value::BulkString(bytes) => bytes.as_slice(),
                    Value::SimpleString(text) => text.as_bytes(),
                    other => {
                        tracing::warn!(
                            channel = %channel_name,
                            value = ?other,
                            "ignoring non-string redis pub/sub payload"
                        );

                        return;
                    }
                };

                let sender = self.lock().channels.get(channel_name).cloned();

                match sender {
                    Some(ChannelSender::Event(tx)) => match WireMessage::try_from(payload_bytes) {
                        Ok(wire) => {
                            let _ = tx.send(wire.into());
                        }
                        Err(error) => {
                            tracing::warn!(
                                channel = %channel_name,
                                %error,
                                "ignoring malformed redis event bus message"
                            );
                        }
                    },
                    Some(ChannelSender::Live(tx)) => {
                        match LiveWireMessage::try_from(payload_bytes) {
                            Ok(wire) => {
                                let _ = tx.send(wire.into());
                            }
                            Err(error) => {
                                tracing::warn!(
                                    channel = %channel_name,
                                    %error,
                                    "ignoring malformed redis live object message"
                                );
                            }
                        }
                    }
                    None => {}
                }
            }

            PushKind::Disconnection => {
                tracing::warn!("redis connection lost");

                let mut state = self.lock();
                state.generation = state.generation.wrapping_add(1);
                state.channels.clear();
            }

            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use canopy_protocol::{LiveObjectId, PluginInstanceId, TenantId, UserId};
    use serde_json::json;
    use uuid::Uuid;

    use super::*;
    use crate::{
        Event, EventSource, LiveObjectChannel, LiveObjectControlEvent, PluginPolicy,
        redis::{ChannelPrefix, RedisBusChannel, RedisLiveChannel},
    };

    fn sample_event_channel(id: u128) -> (RedisBusChannel, EventSource) {
        let tenant = TenantId::from(Uuid::from_u128(1));

        let source = EventSource::PluginInstance {
            instance_id: PluginInstanceId::from(Uuid::from_u128(id)),
        };

        let channel = RedisBusChannel::new(&ChannelPrefix::default(), tenant, source);

        (channel, source)
    }

    fn sample_live_channel(id: u128) -> RedisLiveChannel {
        let tenant = TenantId::from(Uuid::from_u128(1));
        let object_id = LiveObjectId::from(Uuid::from_u128(id));

        RedisLiveChannel::new(
            &ChannelPrefix::default(),
            tenant,
            LiveObjectChannel::Ops(object_id),
        )
    }

    fn sample_event(source: EventSource, name: &str) -> EventBusMessage {
        EventBusMessage {
            event: Event {
                name: name.into(),
                source,
                payload: json!({ "ok": true }),
            },
            access: PluginPolicy::Public,
        }
    }

    fn sample_live(seq: u64, payload: Vec<u8>) -> LiveObjectBusMessage {
        LiveObjectBusMessage::Update {
            origin_node_id: Uuid::from_u128(1),
            origin_conn_id: 2,
            seq,
            author_id: UserId::from(Uuid::from_u128(3)),
            payload,
        }
    }

    fn encode_live(message: LiveObjectBusMessage) -> Vec<u8> {
        Vec::try_from(LiveWireMessage::from(message)).unwrap()
    }

    fn bulk_push(channel: &str, payload: Vec<u8>) -> PushInfo {
        PushInfo {
            kind: PushKind::Message,
            data: vec![
                Value::BulkString(channel.as_bytes().to_vec()),
                Value::BulkString(payload),
            ],
        }
    }

    #[test]
    fn delivers_valid_event_and_live_push_messages_to_matching_channel_only() {
        let map = ChannelMap::default();
        let (event_channel, source) = sample_event_channel(10);
        let live_channel = sample_live_channel(20);
        let (event_tx, mut event_rx) = broadcast::channel(8);
        let (live_tx, mut live_rx) = broadcast::channel(8);

        {
            let mut state = map.lock();

            state.channels.insert(
                event_channel.as_str().to_owned(),
                ChannelSender::Event(event_tx),
            );

            state.channels.insert(
                live_channel.as_str().to_owned(),
                ChannelSender::Live(live_tx),
            );
        }

        let expected_event = sample_event(source, "todo.created");
        let event_payload = Vec::try_from(WireMessage::from(expected_event.clone())).unwrap();
        let event_text = String::from_utf8(event_payload.clone()).unwrap();

        let expected_live = sample_live(7, vec![0x00, 0x80, 0xfe, 0xff]);
        let live_payload = encode_live(expected_live.clone());

        map.handle_push(bulk_push(event_channel.as_str(), event_payload));

        map.handle_push(PushInfo {
            kind: PushKind::Message,
            data: vec![
                Value::SimpleString(event_channel.as_str().to_owned()),
                Value::SimpleString(event_text),
            ],
        });

        map.handle_push(bulk_push(live_channel.as_str(), live_payload));

        map.handle_push(bulk_push("unknown:channel", b"ignored".to_vec()));

        assert_eq!(event_rx.try_recv().unwrap(), expected_event);
        assert_eq!(event_rx.try_recv().unwrap(), expected_event);

        assert_eq!(
            event_rx.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        );

        assert_eq!(live_rx.try_recv().unwrap(), expected_live);

        assert_eq!(
            live_rx.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        );
    }

    #[test]
    fn ignores_malformed_and_non_string_pushes_without_consuming_buffer_capacity() {
        let map = ChannelMap::default();
        let (event_channel, source) = sample_event_channel(10);
        let live_channel = sample_live_channel(20);
        let (event_tx, mut event_rx) = broadcast::channel(2);
        let (live_tx, mut live_rx) = broadcast::channel(2);

        {
            let mut state = map.lock();

            state.channels.insert(
                event_channel.as_str().to_owned(),
                ChannelSender::Event(event_tx),
            );

            state.channels.insert(
                live_channel.as_str().to_owned(),
                ChannelSender::Live(live_tx),
            );
        }

        let mut live_with_trailing = encode_live(LiveObjectBusMessage::Control(
            LiveObjectControlEvent::AccessChanged,
        ));

        live_with_trailing.push(0x00);

        let bad_pushes = [
            bulk_push(event_channel.as_str(), b"not json".to_vec()),
            bulk_push(event_channel.as_str(), b"{}".to_vec()),
            bulk_push(live_channel.as_str(), vec![0xff, 0xff, 0xff]),
            bulk_push(live_channel.as_str(), live_with_trailing),
            PushInfo {
                kind: PushKind::Message,
                data: vec![
                    Value::BulkString(event_channel.as_str().as_bytes().to_vec()),
                    Value::Int(7),
                ],
            },
            PushInfo {
                kind: PushKind::Message,
                data: vec![
                    Value::BulkString(live_channel.as_str().as_bytes().to_vec()),
                    Value::Nil,
                ],
            },
            PushInfo {
                kind: PushKind::Message,
                data: vec![Value::BulkString(
                    event_channel.as_str().as_bytes().to_vec(),
                )],
            },
            PushInfo {
                kind: PushKind::Message,
                data: vec![
                    Value::BulkString(event_channel.as_str().as_bytes().to_vec()),
                    Value::BulkString(b"a".to_vec()),
                    Value::BulkString(b"b".to_vec()),
                ],
            },
            PushInfo {
                kind: PushKind::Message,
                data: vec![
                    Value::BulkString(vec![0xff, 0xfe]),
                    Value::BulkString(b"payload".to_vec()),
                ],
            },
            PushInfo {
                kind: PushKind::Message,
                data: vec![Value::Int(1), Value::BulkString(b"payload".to_vec())],
            },
        ];

        for push in bad_pushes {
            map.handle_push(push);
        }

        let event_one = sample_event(source, "event.1");
        let event_two = sample_event(source, "event.2");

        let live_one = LiveObjectBusMessage::Control(LiveObjectControlEvent::AccessChanged);
        let live_two = LiveObjectBusMessage::Control(LiveObjectControlEvent::Deleted);

        map.handle_push(bulk_push(
            event_channel.as_str(),
            Vec::try_from(WireMessage::from(event_one.clone())).unwrap(),
        ));

        map.handle_push(bulk_push(
            event_channel.as_str(),
            Vec::try_from(WireMessage::from(event_two.clone())).unwrap(),
        ));

        map.handle_push(bulk_push(
            live_channel.as_str(),
            encode_live(live_one.clone()),
        ));

        map.handle_push(bulk_push(
            live_channel.as_str(),
            encode_live(live_two.clone()),
        ));

        // Deliver both buffered valid frames without lag errors.
        assert_eq!(event_rx.try_recv().unwrap(), event_one);
        assert_eq!(event_rx.try_recv().unwrap(), event_two);
        assert_eq!(live_rx.try_recv().unwrap(), live_one);
        assert_eq!(live_rx.try_recv().unwrap(), live_two);
    }

    #[test]
    fn disconnection_push_clears_all_channels_and_closes_receivers() {
        let map = ChannelMap::default();
        let (event_channel, _) = sample_event_channel(10);
        let live_channel = sample_live_channel(20);
        let (event_tx, mut event_rx) = broadcast::channel(8);
        let (live_tx, mut live_rx) = broadcast::channel(8);

        let gen_before = {
            let mut state = map.lock();

            state
                .channels
                .insert(event_channel.into(), ChannelSender::Event(event_tx));

            state
                .channels
                .insert(live_channel.into(), ChannelSender::Live(live_tx));

            state.generation
        };

        map.handle_push(PushInfo {
            kind: PushKind::Disconnection,
            data: vec![],
        });

        assert!(map.is_empty());
        assert_ne!(map.lock().generation, gen_before);

        assert_eq!(
            event_rx.try_recv(),
            Err(broadcast::error::TryRecvError::Closed)
        );

        assert_eq!(
            live_rx.try_recv(),
            Err(broadcast::error::TryRecvError::Closed)
        );
    }
}
