//! Tenant- and source-scoped Redis Pub/Sub channel name.

use std::{borrow::Borrow, fmt};

use canopy_protocol::{TenantId, events::EventSource};
use redis::{RedisWrite, ToRedisArgs, ToSingleRedisArg};

use super::ChannelPrefix;

/// Redis Pub/Sub channel name scoped to a prefix, tenant, and event source.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RedisBusChannel(String);

impl RedisBusChannel {
    /// Builds a Redis Pub/Sub channel name for a prefix, tenant, and event source.
    pub fn new(prefix: &ChannelPrefix, tenant_id: TenantId, source: EventSource) -> Self {
        let name = match source {
            EventSource::PluginInstance { instance_id } => {
                format!("{prefix}:tenant:{tenant_id}:plugin_instance:{instance_id}")
            }
        };

        Self(name)
    }

    /// Returns the channel name as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<RedisBusChannel> for String {
    fn from(channel: RedisBusChannel) -> Self {
        channel.0
    }
}

impl AsRef<str> for RedisBusChannel {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for RedisBusChannel {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RedisBusChannel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl ToRedisArgs for RedisBusChannel {
    fn write_redis_args<W>(&self, out: &mut W)
    where
        W: ?Sized + RedisWrite,
    {
        self.0.write_redis_args(out);
    }
}

impl ToSingleRedisArg for RedisBusChannel {}

#[cfg(test)]
mod tests {
    use canopy_protocol::PluginInstanceId;
    use uuid::Uuid;

    use super::*;

    #[test]
    fn formats_channel_scoped_by_prefix_tenant_and_source() {
        let prefix = ChannelPrefix::default();
        let tenant = TenantId::from(Uuid::from_u128(1));
        let instance = PluginInstanceId::from(Uuid::from_u128(2));

        let source = EventSource::PluginInstance {
            instance_id: instance,
        };

        let channel = RedisBusChannel::new(&prefix, tenant, source);

        assert_eq!(
            channel.as_str(),
            format!("canopy:events:tenant:{tenant}:plugin_instance:{instance}")
        );

        assert_eq!(
            channel.to_string(),
            format!("canopy:events:tenant:{tenant}:plugin_instance:{instance}")
        );
    }

    #[test]
    fn distinguishes_prefixes_tenants_and_sources() {
        let prefix_a: ChannelPrefix = "canopy:alpha".parse().unwrap();
        let prefix_b: ChannelPrefix = "canopy:beta".parse().unwrap();
        let tenant_a = TenantId::from(Uuid::from_u128(1));
        let tenant_b = TenantId::from(Uuid::from_u128(2));

        let source_a = EventSource::PluginInstance {
            instance_id: PluginInstanceId::from(Uuid::from_u128(10)),
        };

        let source_b = EventSource::PluginInstance {
            instance_id: PluginInstanceId::from(Uuid::from_u128(11)),
        };

        let base = RedisBusChannel::new(&prefix_a, tenant_a, source_a);

        assert_ne!(base, RedisBusChannel::new(&prefix_b, tenant_a, source_a));
        assert_ne!(base, RedisBusChannel::new(&prefix_a, tenant_b, source_a));
        assert_ne!(base, RedisBusChannel::new(&prefix_a, tenant_a, source_b));
    }
}
