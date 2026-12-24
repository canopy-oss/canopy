//! Redis Pub/Sub channel name for LiveObject topics.

use std::{borrow::Borrow, fmt};

use canopy_protocol::TenantId;
use redis::{RedisWrite, ToRedisArgs, ToSingleRedisArg};

use crate::LiveObjectChannel;

use super::ChannelPrefix;

/// Redis Pub/Sub channel name derived from a [`ChannelPrefix`], [`TenantId`], and [`LiveObjectChannel`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RedisLiveChannel(String);

impl RedisLiveChannel {
    /// Builds a Redis Pub/Sub channel name for `tenant_id` and `channel` under `prefix`.
    pub fn new(prefix: &ChannelPrefix, tenant_id: TenantId, channel: LiveObjectChannel) -> Self {
        let name = match channel {
            LiveObjectChannel::Ops(id) => format!("{prefix}:live:{tenant_id}:{id}:ops"),
            LiveObjectChannel::Presence(id) => format!("{prefix}:live:{tenant_id}:{id}:presence"),
            LiveObjectChannel::Control(id) => format!("{prefix}:live:{tenant_id}:{id}:ctrl"),
        };

        Self(name)
    }

    /// Returns the formatted Redis channel name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<RedisLiveChannel> for String {
    fn from(channel: RedisLiveChannel) -> Self {
        channel.0
    }
}

impl AsRef<str> for RedisLiveChannel {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for RedisLiveChannel {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RedisLiveChannel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl ToRedisArgs for RedisLiveChannel {
    fn write_redis_args<W>(&self, out: &mut W)
    where
        W: ?Sized + RedisWrite,
    {
        self.0.write_redis_args(out);
    }
}

impl ToSingleRedisArg for RedisLiveChannel {}

#[cfg(test)]
mod tests {
    use canopy_protocol::{LiveObjectId, PluginInstanceId, events::EventSource};
    use uuid::Uuid;

    use super::*;
    use crate::RedisBusChannel;

    #[test]
    fn formats_distinct_channels_per_topic_and_tenant() {
        let prefix = ChannelPrefix::default();
        let tenant = TenantId::from(Uuid::from_u128(1));
        let object_id = LiveObjectId::from(Uuid::from_u128(2));

        let ops = RedisLiveChannel::new(&prefix, tenant, LiveObjectChannel::Ops(object_id));

        let presence =
            RedisLiveChannel::new(&prefix, tenant, LiveObjectChannel::Presence(object_id));

        let control = RedisLiveChannel::new(&prefix, tenant, LiveObjectChannel::Control(object_id));

        assert_eq!(
            ops.as_str(),
            format!("{prefix}:live:{tenant}:{object_id}:ops")
        );

        assert_eq!(
            presence.as_str(),
            format!("{prefix}:live:{tenant}:{object_id}:presence")
        );

        assert_eq!(
            control.as_str(),
            format!("{prefix}:live:{tenant}:{object_id}:ctrl")
        );

        assert_ne!(ops, presence);
        assert_ne!(ops, control);
        assert_ne!(presence, control);
    }

    #[test]
    fn distinguishes_prefixes_tenants_objects_and_event_channels() {
        let prefix_a: ChannelPrefix = "canopy:alpha".parse().unwrap();
        let prefix_b: ChannelPrefix = "canopy:beta".parse().unwrap();
        let tenant_a = TenantId::from(Uuid::from_u128(1));
        let tenant_b = TenantId::from(Uuid::from_u128(2));
        let object_a = LiveObjectId::from(Uuid::from_u128(10));
        let object_b = LiveObjectId::from(Uuid::from_u128(11));

        let base = RedisLiveChannel::new(&prefix_a, tenant_a, LiveObjectChannel::Ops(object_a));

        assert_ne!(
            base,
            RedisLiveChannel::new(&prefix_b, tenant_a, LiveObjectChannel::Ops(object_a))
        );

        assert_ne!(
            base,
            RedisLiveChannel::new(&prefix_a, tenant_b, LiveObjectChannel::Ops(object_a))
        );

        assert_ne!(
            base,
            RedisLiveChannel::new(&prefix_a, tenant_a, LiveObjectChannel::Ops(object_b))
        );

        for raw_prefix in [
            "canopy:alpha",
            "canopy:live",
            "canopy:tenant",
            "canopy:events:live",
            "canopy:",
        ] {
            let prefix: ChannelPrefix = raw_prefix.parse().unwrap();

            let event_channel = RedisBusChannel::new(
                &prefix,
                tenant_a,
                EventSource::PluginInstance {
                    instance_id: PluginInstanceId::from(Uuid::from_u128(10)),
                },
            );

            for topic in [
                LiveObjectChannel::Ops(object_a),
                LiveObjectChannel::Presence(object_a),
                LiveObjectChannel::Control(object_a),
            ] {
                let live_channel = RedisLiveChannel::new(&prefix, tenant_a, topic);

                assert_ne!(live_channel.as_str(), event_channel.as_str());
            }
        }
    }
}
