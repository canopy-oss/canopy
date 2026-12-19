use anyhow::anyhow;
use serde::{Serialize, de::DeserializeOwned};

pub use canopy_protocol::{
    AcpEventSubscription, AcpSessionId, ChildCursor, ChildPage, ChildQuery, CollectionKey,
    CompositeKey, DateTime, Direction, GroupId, InvalidName, InvalidVersion, JsonObject,
    NewAgentSession, ObjectCursor, ObjectPage, ObjectQuery, PluginIdentity, PluginInstance,
    PluginInstanceId, PluginName, PluginPolicy, PluginVersion, RangeFilter, RangeKey,
    StorageKeyError, StoredObject, UserId, Utc,
};

use crate::{RpcError, canopy::server_plugin::plugin_runtime_service as wit};

/// Error returned by [`PluginRuntimeService`] operations.
#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error("invalid runtime request: {0}")]
    InvalidRequest(#[source] anyhow::Error),
    #[error("runtime internal error: {0}")]
    Internal(#[source] anyhow::Error),
}

impl From<wit::RuntimeError> for RuntimeError {
    fn from(value: wit::RuntimeError) -> Self {
        match value {
            wit::RuntimeError::InvalidArgument(message) => Self::InvalidRequest(anyhow!(message)),
            wit::RuntimeError::Engine(message) => Self::Internal(anyhow!(message)),
        }
    }
}

impl From<serde_json::Error> for RuntimeError {
    fn from(error: serde_json::Error) -> Self {
        Self::Internal(error.into())
    }
}

impl From<StorageKeyError> for RuntimeError {
    fn from(error: StorageKeyError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<InvalidName> for RuntimeError {
    fn from(error: InvalidName) -> Self {
        Self::Internal(error.into())
    }
}

impl From<InvalidVersion> for RuntimeError {
    fn from(error: InvalidVersion) -> Self {
        Self::Internal(error.into())
    }
}

impl From<canopy_protocol::chrono::ParseError> for RuntimeError {
    fn from(error: canopy_protocol::chrono::ParseError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<canopy_protocol::uuid::Error> for RuntimeError {
    fn from(error: canopy_protocol::uuid::Error) -> Self {
        Self::Internal(error.into())
    }
}

impl<E> From<RuntimeError> for RpcError<E> {
    fn from(error: RuntimeError) -> Self {
        Self::Other(error.into())
    }
}

impl From<CompositeKey> for wit::CompositeKey {
    fn from(key: CompositeKey) -> Self {
        Self {
            collection_key: key.collection_key.into(),
            range_key: key.range_key.map(Into::into),
        }
    }
}

impl TryFrom<wit::CompositeKey> for CompositeKey {
    type Error = RuntimeError;

    fn try_from(key: wit::CompositeKey) -> Result<Self, Self::Error> {
        let collection_key = CollectionKey::try_from(key.collection_key)?;
        let range_key = key.range_key.map(RangeKey::try_from).transpose()?;

        Ok(Self {
            collection_key,
            range_key,
        })
    }
}

impl From<Direction> for wit::Direction {
    fn from(direction: Direction) -> Self {
        match direction {
            Direction::Asc => Self::Asc,
            Direction::Desc => Self::Desc,
        }
    }
}

impl From<RangeFilter> for wit::RangeFilter {
    fn from(range: RangeFilter) -> Self {
        Self {
            start: range.start.map(Into::into),
            end: range.end.map(Into::into),
        }
    }
}

impl From<ObjectQuery> for wit::Query {
    fn from(query: ObjectQuery) -> Self {
        Self {
            collection_key: query.collection_key.into(),
            range: query.range.map(Into::into),
            after: query.after.map(|cursor| wit::ObjectCursor {
                range_key: cursor.range_key.map(Into::into),
            }),
            limit: query.limit.get(),
            direction: query.direction.into(),
        }
    }
}

impl TryFrom<wit::ObjectCursor> for ObjectCursor {
    type Error = RuntimeError;

    fn try_from(cursor: wit::ObjectCursor) -> Result<Self, Self::Error> {
        Ok(Self {
            range_key: cursor.range_key.map(TryInto::try_into).transpose()?,
        })
    }
}

impl<T: DeserializeOwned> TryFrom<wit::ObjectPage> for ObjectPage<T> {
    type Error = RuntimeError;

    fn try_from(page: wit::ObjectPage) -> Result<Self, Self::Error> {
        let objects = page
            .objects
            .into_iter()
            .map(TryInto::try_into)
            .collect::<Result<_, _>>()?;

        Ok(Self {
            objects,
            next: page.next.map(TryInto::try_into).transpose()?,
        })
    }
}

impl From<PluginIdentity> for wit::PluginIdentity {
    fn from(plugin: PluginIdentity) -> Self {
        Self {
            name: plugin.name.to_string(),
            version: plugin.version.to_string(),
        }
    }
}

impl TryFrom<wit::PluginIdentity> for PluginIdentity {
    type Error = RuntimeError;

    fn try_from(plugin: wit::PluginIdentity) -> Result<Self, Self::Error> {
        let name = PluginName::new(plugin.name)?;
        let version = PluginVersion::new(plugin.version)?;

        Ok(Self::new(name, version))
    }
}

impl From<ChildQuery> for wit::ChildQuery {
    fn from(query: ChildQuery) -> Self {
        Self {
            plugin: query.plugin.map(Into::into),
            after: query.after.map(|cursor| wit::ChildCursor {
                created_at: cursor.created_at.to_rfc3339(),
                id: cursor.id.to_string(),
            }),
            limit: query.limit.get(),
        }
    }
}

impl TryFrom<wit::ChildCursor> for ChildCursor {
    type Error = RuntimeError;

    fn try_from(cursor: wit::ChildCursor) -> Result<Self, Self::Error> {
        Ok(Self {
            created_at: cursor.created_at.parse()?,
            id: cursor.id.parse()?,
        })
    }
}

impl TryFrom<wit::ChildPage> for ChildPage {
    type Error = RuntimeError;

    fn try_from(page: wit::ChildPage) -> Result<Self, Self::Error> {
        let children = page
            .children
            .into_iter()
            .map(TryInto::try_into)
            .collect::<Result<_, _>>()?;

        Ok(Self {
            children,
            next: page.next.map(TryInto::try_into).transpose()?,
        })
    }
}

impl<T: DeserializeOwned> TryFrom<wit::Object> for StoredObject<T> {
    type Error = RuntimeError;

    fn try_from(object: wit::Object) -> Result<Self, Self::Error> {
        let key = CompositeKey::try_from(object.key)?;
        let created_at = object.created_at.parse()?;
        let updated_at = object.updated_at.as_deref().map(str::parse).transpose()?;
        let value = serde_json::from_str(&object.value)?;

        Ok(Self {
            key,
            revision: object.revision,
            created_by: object.created_by.parse()?,
            updated_by: object.updated_by.parse()?,
            created_at,
            updated_at,
            value,
        })
    }
}

impl TryFrom<wit::PluginInstance> for PluginInstance {
    type Error = RuntimeError;

    fn try_from(instance: wit::PluginInstance) -> Result<Self, Self::Error> {
        let id = instance.id.parse()?;
        let parent = instance.parent.as_deref().map(str::parse).transpose()?;
        let identity = PluginIdentity::try_from(instance.plugin)?;
        let config: JsonObject = serde_json::from_str(&instance.config)?;
        let metadata: JsonObject = serde_json::from_str(&instance.metadata)?;
        let created_at = instance.created_at.parse()?;
        let updated_at = instance.updated_at.parse()?;

        Ok(Self {
            id,
            identity,
            created_by: instance.created_by.parse()?,
            updated_by: instance.updated_by.parse()?,
            parent,
            config,
            metadata,
            created_at,
            updated_at,
        })
    }
}

impl From<PluginPolicy> for wit::AccessPolicy {
    fn from(policy: PluginPolicy) -> Self {
        match policy {
            PluginPolicy::Inherited => Self::Inherited,
            PluginPolicy::Public => Self::Public,
            PluginPolicy::Membership { users, groups } => Self::Membership(wit::MembershipPolicy {
                users: users.into_iter().map(|id| id.to_string()).collect(),
                groups: groups.into_iter().map(|id| id.to_string()).collect(),
            }),
        }
    }
}

/// Host runtime client for plugin-scoped storage and plugin instance management.
#[derive(Clone, Copy, Debug, Default)]
pub struct PluginRuntimeService;

impl TryFrom<AcpEventSubscription> for wit::EventSubscription {
    type Error = RuntimeError;

    fn try_from(sub: AcpEventSubscription) -> Result<Self, Self::Error> {
        let filter = sub.filter.as_ref().map(serde_json::to_string).transpose()?;

        Ok(Self {
            event_name: sub.event_name,
            filter,
        })
    }
}

impl TryFrom<NewAgentSession> for wit::NewAgentSession {
    type Error = RuntimeError;

    fn try_from(session: NewAgentSession) -> Result<Self, Self::Error> {
        let context = session
            .context
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;

        let subscriptions = session
            .subscriptions
            .into_iter()
            .map(TryInto::try_into)
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Self {
            agent_id: session.agent_id.to_string(),
            prompt: session.prompt,
            context,
            subscriptions,
        })
    }
}

impl PluginRuntimeService {
    pub const fn new() -> Self {
        Self
    }

    pub async fn put_object<T: Serialize + DeserializeOwned>(
        &self,
        key: CompositeKey,
        value: &T,
    ) -> Result<StoredObject<T>, RuntimeError> {
        let object = wit::put_object(wit::Put {
            key: key.into(),
            value: serde_json::to_string(value)?,
        })
        .await?;

        object.try_into()
    }

    pub async fn get_object<T: DeserializeOwned>(
        &self,
        key: CompositeKey,
    ) -> Result<Option<StoredObject<T>>, RuntimeError> {
        let object = wit::get_object(key.into()).await?;

        object.map(TryInto::try_into).transpose()
    }

    pub async fn query_objects<T: DeserializeOwned>(
        &self,
        query: ObjectQuery,
    ) -> Result<ObjectPage<T>, RuntimeError> {
        wit::query_objects(query.into()).await?.try_into()
    }

    pub async fn delete_object<T: DeserializeOwned>(
        &self,
        key: CompositeKey,
    ) -> Result<Option<StoredObject<T>>, RuntimeError> {
        let object = wit::delete_object(key.into()).await?;

        object.map(TryInto::try_into).transpose()
    }

    pub async fn create_instance<C: Serialize>(
        &self,
        plugin: PluginIdentity,
        config: &C,
    ) -> Result<PluginInstance, RuntimeError> {
        self.create_instance_with_metadata(plugin, config, &serde_json::json!({}))
            .await
    }

    pub async fn create_instance_with_metadata<C: Serialize, M: Serialize>(
        &self,
        plugin: PluginIdentity,
        config: &C,
        metadata: &M,
    ) -> Result<PluginInstance, RuntimeError> {
        let instance = wit::create_instance(wit::NewPluginInstance {
            plugin: plugin.into(),
            config: serde_json::to_string(config)?,
            metadata: serde_json::to_string(metadata)?,
        })
        .await?;

        instance.try_into()
    }

    /// Lists one page of visible direct children in creation and ID order.
    pub async fn list_children(&self, query: ChildQuery) -> Result<ChildPage, RuntimeError> {
        wit::list_children(query.into()).await?.try_into()
    }

    /// Reads `id`, which must be a direct child of the calling instance.
    pub async fn get_child_instance(
        &self,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, RuntimeError> {
        let instance = wit::get_child_instance(id.to_string()).await?;

        instance.map(TryInto::try_into).transpose()
    }

    /// Deletes `id` and its descendants, which must be a direct child of the
    /// calling instance.
    pub async fn delete_child_instance(
        &self,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, RuntimeError> {
        let instance = wit::delete_child_instance(id.to_string()).await?;

        instance.map(TryInto::try_into).transpose()
    }

    /// Merges `patch` into the calling instance's metadata. The host supplies
    /// the instance identifier, so the target cannot be chosen.
    pub async fn update_metadata<C: Serialize>(
        &self,
        patch: &C,
    ) -> Result<PluginInstance, RuntimeError> {
        let instance = wit::update_metadata(serde_json::to_string(patch)?).await?;

        instance.try_into()
    }

    /// Merges `patch` into the config of `id`, which must be a direct child of
    /// the calling instance.
    pub async fn update_child_config<C: Serialize>(
        &self,
        id: PluginInstanceId,
        patch: &C,
    ) -> Result<PluginInstance, RuntimeError> {
        let instance =
            wit::update_child_config(id.to_string(), serde_json::to_string(patch)?).await?;

        instance.try_into()
    }

    /// Replaces the access policy of `id`, which must be a direct child of the
    /// calling instance.
    pub async fn update_child_access_policy(
        &self,
        id: PluginInstanceId,
        policy: PluginPolicy,
    ) -> Result<PluginInstance, RuntimeError> {
        let instance = wit::update_child_access_policy(id.to_string(), policy.into()).await?;

        instance.try_into()
    }

    /// Creates a new ACP agent session with optional initial event subscriptions scoped to this instance.
    pub async fn create_agent_session(
        &self,
        session: NewAgentSession,
    ) -> Result<AcpSessionId, RuntimeError> {
        let id = wit::create_agent_session(session.try_into()?).await?;

        Ok(id.parse()?)
    }
}
