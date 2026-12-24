//! Wire envelopes for Redis Pub/Sub event and LiveObject messages.

use serde::{Deserialize, Serialize};

use crate::{Event, EventBusMessage, LiveObjectBusMessage, PluginPolicy};

/// Serialized JSON event bus message carried over Redis Pub/Sub.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct WireMessage {
    event: Event,
    access: PluginPolicy,
}

impl From<EventBusMessage> for WireMessage {
    fn from(value: EventBusMessage) -> Self {
        Self {
            event: value.event,
            access: value.access,
        }
    }
}

impl From<WireMessage> for EventBusMessage {
    fn from(value: WireMessage) -> Self {
        Self {
            event: value.event,
            access: value.access,
        }
    }
}

impl TryFrom<WireMessage> for Vec<u8> {
    type Error = serde_json::Error;

    fn try_from(value: WireMessage) -> Result<Self, Self::Error> {
        serde_json::to_vec(&value)
    }
}

impl TryFrom<&[u8]> for WireMessage {
    type Error = serde_json::Error;

    fn try_from(value: &[u8]) -> Result<Self, Self::Error> {
        serde_json::from_slice(value)
    }
}

/// Serialized CBOR LiveObject bus message carried over Redis Pub/Sub.
#[derive(Debug)]
pub(super) struct LiveWireMessage(LiveObjectBusMessage);

impl From<LiveObjectBusMessage> for LiveWireMessage {
    fn from(value: LiveObjectBusMessage) -> Self {
        Self(value)
    }
}

impl From<LiveWireMessage> for LiveObjectBusMessage {
    fn from(value: LiveWireMessage) -> Self {
        value.0
    }
}

impl TryFrom<LiveWireMessage> for Vec<u8> {
    type Error = anyhow::Error;

    fn try_from(value: LiveWireMessage) -> Result<Self, Self::Error> {
        let mut bytes = Vec::new();

        ciborium::into_writer(&value.0, &mut bytes)?;

        Ok(bytes)
    }
}

impl TryFrom<&[u8]> for LiveWireMessage {
    type Error = anyhow::Error;

    fn try_from(mut value: &[u8]) -> Result<Self, Self::Error> {
        let message: LiveObjectBusMessage = ciborium::from_reader(&mut value)?;

        if !value.is_empty() {
            anyhow::bail!("trailing bytes after redis live object message");
        }

        Ok(Self(message))
    }
}

#[cfg(test)]
mod tests {
    use canopy_protocol::{GroupId, PluginInstanceId, UserId};
    use serde_json::json;
    use uuid::Uuid;

    use super::*;
    use crate::{EventSource, LiveObjectControlEvent};

    fn sample_message(access: PluginPolicy) -> EventBusMessage {
        let instance_id = PluginInstanceId::from(Uuid::from_u128(10));

        EventBusMessage {
            event: Event {
                name: "todo.updated".into(),
                source: EventSource::PluginInstance { instance_id },
                payload: json!({
                    "id": "item-1",
                    "nested": [1, true, null, { "k": "v" }],
                }),
            },
            access,
        }
    }

    #[test]
    fn round_trips_all_access_policies() {
        let user_id = UserId::from(Uuid::from_u128(20));
        let group_id = GroupId::from(Uuid::from_u128(30));

        let policies = [
            PluginPolicy::Inherited,
            PluginPolicy::Public,
            PluginPolicy::Membership {
                users: vec![user_id],
                groups: vec![group_id],
            },
        ];

        for policy in policies {
            let original = sample_message(policy);
            let encoded = Vec::try_from(WireMessage::from(original.clone())).unwrap();
            let decoded = WireMessage::try_from(encoded.as_slice()).unwrap();

            assert_eq!(EventBusMessage::from(decoded), original);
        }
    }

    #[test]
    fn rejects_invalid_json_bytes() {
        assert!(WireMessage::try_from(b"not json".as_slice()).is_err());
        assert!(WireMessage::try_from(b"".as_slice()).is_err());
        assert!(WireMessage::try_from(b"{}".as_slice()).is_err());
    }

    #[test]
    fn live_wire_message_round_trips_compactly_and_rejects_invalid_or_trailing_bytes() {
        let messages = [
            LiveObjectBusMessage::Update {
                origin_node_id: Uuid::from_u128(1),
                origin_conn_id: 42,
                seq: 9,
                author_id: UserId::from(Uuid::from_u128(5)),
                payload: vec![0xab; 1024],
            },
            LiveObjectBusMessage::Presence {
                origin_node_id: Uuid::from_u128(2),
                origin_conn_id: 7,
                user_id: UserId::from(Uuid::from_u128(6)),
                client_id: 7,
                payload: vec![0x00, 0x80, 0xfe, 0xff],
            },
            LiveObjectBusMessage::Control(LiveObjectControlEvent::AccessChanged),
            LiveObjectBusMessage::Control(LiveObjectControlEvent::Deleted),
            LiveObjectBusMessage::Control(LiveObjectControlEvent::Compacted {
                snapshot_seq: 50,
                byte_size: 4096,
            }),
        ];

        for message in messages {
            let bytes = Vec::try_from(LiveWireMessage::from(message.clone())).unwrap();

            if let LiveObjectBusMessage::Update { ref payload, .. } = message {
                assert!(bytes.len() < payload.len() + 160);
            }

            let decoded = LiveWireMessage::try_from(bytes.as_slice()).unwrap();

            assert_eq!(LiveObjectBusMessage::from(decoded), message);

            let mut with_trailing = bytes;
            with_trailing.push(0x00);

            assert!(LiveWireMessage::try_from(with_trailing.as_slice()).is_err());
        }

        assert!(LiveWireMessage::try_from(&[0xff, 0xff][..]).is_err());
        assert!(LiveWireMessage::try_from(&[][..]).is_err());
    }
}
