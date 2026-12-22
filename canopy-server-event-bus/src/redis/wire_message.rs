//! JSON wire envelope for Redis Pub/Sub event messages.

use redis::{FromRedisValue, ParsingError, Value};
use serde::{Deserialize, Serialize};

use crate::{Event, EventBusMessage, PluginPolicy};

/// Serialized event bus message carried over Redis Pub/Sub.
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

impl FromRedisValue for WireMessage {
    fn from_redis_value_ref(value: &Value) -> Result<Self, ParsingError> {
        let bytes = match value {
            Value::BulkString(bytes) => bytes.as_slice(),
            Value::SimpleString(text) => text.as_bytes(),
            other => {
                return Err(ParsingError::from(format!(
                    "expected redis string payload, got {other:?}"
                )));
            }
        };

        serde_json::from_slice(bytes).map_err(|error| ParsingError::from(error.to_string()))
    }

    fn from_redis_value(value: Value) -> Result<Self, ParsingError> {
        Self::from_redis_value_ref(&value)
    }
}

#[cfg(test)]
mod tests {
    use canopy_protocol::{GroupId, PluginInstanceId, UserId};
    use serde_json::json;
    use uuid::Uuid;

    use super::*;
    use crate::EventSource;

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
            let decoded = WireMessage::from_redis_value(Value::BulkString(encoded)).unwrap();

            assert_eq!(EventBusMessage::from(decoded), original);
        }
    }

    #[test]
    fn decodes_from_redis_bulk_and_simple_string_values() {
        let original = sample_message(PluginPolicy::Public);
        let bytes = Vec::try_from(WireMessage::from(original.clone())).unwrap();
        let text = String::from_utf8(bytes.clone()).unwrap();

        let from_bulk = WireMessage::from_redis_value(Value::BulkString(bytes)).unwrap();
        let from_simple = WireMessage::from_redis_value(Value::SimpleString(text)).unwrap();

        assert_eq!(EventBusMessage::from(from_bulk), original);
        assert_eq!(EventBusMessage::from(from_simple), original);
    }

    #[test]
    fn rejects_non_string_and_invalid_json_redis_values() {
        assert!(WireMessage::from_redis_value(Value::Int(42)).is_err());
        assert!(WireMessage::from_redis_value(Value::Nil).is_err());
        assert!(WireMessage::from_redis_value(Value::BulkString(b"not json".to_vec())).is_err());
    }
}
