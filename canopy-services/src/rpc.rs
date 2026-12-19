use std::{num::NonZeroUsize, sync::Arc};

use async_trait::async_trait;
use canopy_plugin_cache::PluginIdentity;
use canopy_protocol::{
    AcpSessionId, ChildPage, ChildQuery, CompositeKey, JsonObject, NewAgentSession,
    NewPluginInstance, ObjectPage, PluginApiManifest,
    rpc::{PluginStatus, RpcRequest},
};
use canopy_server_event_bus::{Event, EventBus, EventBusMessage, EventSource};
use canopy_server_repositories::{
    plugin::{
        AccessScope, Object, PluginInstance, PluginPolicy, PluginRepository, PluginRepositoryError,
        Put, Query,
    },
    tenant::TenantId,
    users::{UserId, UserRepository, UserRepositoryError},
};
use moka::future::Cache as MokaCache;

use crate::{
    acp::AcpEventProcessor,
    authz::{AccessRequirement, AuthorizationError, AuthorizationService},
};

pub use canopy_protocol::PluginDescription;
pub use canopy_server_repositories::plugin::PluginInstanceId;

mod runtime;
mod validation;

use runtime::TransactionalPluginRuntime;
use validation::ValidatePayload;

const DEFAULT_MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
const DEFAULT_MANIFEST_CACHE_CAPACITY: NonZeroUsize = NonZeroUsize::new(256).unwrap();

#[derive(Debug, Clone, serde::Serialize)]
pub struct DescribedPluginInstance {
    pub plugin: PluginDescription,
    #[serde(flatten)]
    pub manifest: Arc<PluginApiManifest>,
}

/// Decoded plugin output paired with its raw serialized byte size.
#[derive(Debug, Clone)]
pub struct PluginData<T> {
    pub value: T,
    pub raw_bytes: usize,
}

impl<T> PluginData<T> {
    pub fn new(value: T, raw_bytes: usize) -> Self {
        Self { value, raw_bytes }
    }
}

/// Service-level limits and cache settings for [`PluginService`].
#[derive(Debug, Clone)]
pub struct PluginServiceConfig {
    pub manifest_cache_capacity: NonZeroUsize,
    pub max_payload_bytes: usize,
}

impl PluginServiceConfig {
    #[must_use]
    pub fn with_manifest_cache_capacity(self, manifest_cache_capacity: NonZeroUsize) -> Self {
        Self {
            manifest_cache_capacity,
            ..self
        }
    }

    #[must_use]
    pub fn with_max_payload_bytes(self, max_payload_bytes: usize) -> Self {
        Self {
            max_payload_bytes,
            ..self
        }
    }
}

impl Default for PluginServiceConfig {
    fn default() -> Self {
        Self {
            manifest_cache_capacity: DEFAULT_MANIFEST_CACHE_CAPACITY,
            max_payload_bytes: DEFAULT_MAX_PAYLOAD_BYTES,
        }
    }
}

/// Errors returned by [`CanopyPluginRuntime`] host operations during plugin execution.
#[derive(Debug, thiserror::Error)]
pub enum PluginRuntimeError {
    #[error("{0}")]
    InvalidArgument(String),
    #[error("plugin runtime storage error: {0}")]
    Engine(#[source] anyhow::Error),
}

impl From<PluginRepositoryError> for PluginRuntimeError {
    fn from(error: PluginRepositoryError) -> Self {
        match error {
            PluginRepositoryError::NotFound => {
                Self::InvalidArgument("plugin instance not found".into())
            }
            PluginRepositoryError::InvalidRequest(error) => {
                Self::InvalidArgument(error.to_string())
            }
            other => Self::Engine(other.into()),
        }
    }
}

impl From<AuthorizationError> for PluginRuntimeError {
    fn from(error: AuthorizationError) -> Self {
        match error {
            AuthorizationError::Forbidden | AuthorizationError::InsufficientScope(_) => {
                Self::InvalidArgument("agent is not authorized for this plugin instance".into())
            }
            AuthorizationError::Internal(error) => Self::Engine(error),
        }
    }
}

impl From<UserRepositoryError> for PluginRuntimeError {
    fn from(error: UserRepositoryError) -> Self {
        Self::Engine(error.into())
    }
}

/// Host runtime capabilities exposed to an executing plugin within its scoped transaction.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait CanopyPluginRuntime: Send + Sync {
    async fn put_object(&self, object: Put) -> Result<Object, PluginRuntimeError>;

    async fn get_object(&self, key: CompositeKey) -> Result<Option<Object>, PluginRuntimeError>;

    async fn query_objects(&self, query: Query) -> Result<ObjectPage, PluginRuntimeError>;

    async fn delete_object(&self, key: CompositeKey) -> Result<Option<Object>, PluginRuntimeError>;

    async fn create_instance(
        &self,
        instance: NewPluginInstance,
    ) -> Result<PluginInstance, PluginRuntimeError>;

    async fn list_children(&self, query: ChildQuery) -> Result<ChildPage, PluginRuntimeError>;

    async fn get_child_instance(
        &self,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRuntimeError>;

    async fn delete_child_instance(
        &self,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRuntimeError>;

    async fn update_metadata(
        &self,
        patch: JsonObject,
    ) -> Result<PluginInstance, PluginRuntimeError>;

    async fn update_child_config(
        &self,
        id: PluginInstanceId,
        patch: JsonObject,
    ) -> Result<PluginInstance, PluginRuntimeError>;

    async fn update_child_access_policy(
        &self,
        id: PluginInstanceId,
        policy: PluginPolicy,
    ) -> Result<PluginInstance, PluginRuntimeError>;

    async fn create_agent_session(
        &self,
        session: NewAgentSession,
    ) -> Result<AcpSessionId, PluginRuntimeError>;
}

/// Errors returned by a [`PluginExecutor`] implementation.
#[derive(Debug, thiserror::Error)]
pub enum PluginExecutorError {
    #[error("plugin does not contain server module")]
    MissingServerModule,
    #[error("{}", .0.value)]
    PluginError(PluginData<PluginStatus>),
    #[error("plugin execution timed out")]
    Timeout,
    #[error("plugin fault: {0}")]
    PluginFault(#[source] anyhow::Error),
    #[error("internal executor error: {0}")]
    Internal(#[source] anyhow::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum PluginServiceError {
    #[error("plugin instance not found")]
    PluginInstanceNotFound,
    #[error("plugin does not contain server module")]
    MissingServerModule,
    #[error("RPC payload exceeds maximum allowed size")]
    PayloadTooLarge,
    #[error(transparent)]
    PluginError(#[from] PluginStatus),
    #[error("internal engine error: {0}")]
    InternalEngineError(#[source] anyhow::Error),
    #[error("plugin fault: {0}")]
    PluginFault(#[source] anyhow::Error),
    #[error("plugin execution timed out")]
    Timeout,
}

impl PluginServiceError {
    fn clone_shared(shared: &Arc<Self>) -> Self {
        match shared.as_ref() {
            Self::PluginInstanceNotFound => Self::PluginInstanceNotFound,
            Self::MissingServerModule => Self::MissingServerModule,
            Self::PayloadTooLarge => Self::PayloadTooLarge,
            Self::PluginError(status) => Self::PluginError(status.clone()),
            Self::InternalEngineError(error) => {
                Self::InternalEngineError(anyhow::anyhow!("{error}"))
            }
            Self::PluginFault(error) => Self::PluginFault(anyhow::anyhow!("{error}")),
            Self::Timeout => Self::Timeout,
        }
    }
}

impl From<PluginExecutorError> for PluginServiceError {
    fn from(value: PluginExecutorError) -> Self {
        match value {
            PluginExecutorError::MissingServerModule => Self::MissingServerModule,
            PluginExecutorError::PluginError(status) => Self::PluginError(status.value),
            PluginExecutorError::Timeout => Self::Timeout,
            PluginExecutorError::PluginFault(error) => Self::PluginFault(error),
            PluginExecutorError::Internal(error) => Self::InternalEngineError(error),
        }
    }
}

impl From<PluginRepositoryError> for PluginServiceError {
    fn from(value: PluginRepositoryError) -> Self {
        Self::InternalEngineError(value.into())
    }
}

impl From<AuthorizationError> for PluginServiceError {
    fn from(value: AuthorizationError) -> Self {
        match value {
            AuthorizationError::Forbidden | AuthorizationError::InsufficientScope(_) => {
                Self::PluginInstanceNotFound
            }
            AuthorizationError::Internal(error) => Self::InternalEngineError(error),
        }
    }
}

/// Request context and serialized arguments passed to a [`PluginExecutor`].
#[derive(Debug)]
pub struct PluginInvocation {
    pub tenant_id: TenantId,
    pub user_id: UserId,
    pub instance: PluginInstance,
    pub function: String,
    pub args: String,
}

/// Event emitted by a plugin invocation before its delivery policy and source are finalized.
#[derive(Debug, Clone)]
pub struct EmittedPluginEvent {
    pub name: String,
    pub payload: serde_json::Value,
    pub access: PluginPolicy,
}

/// JSON result and emitted events returned by a successful [`PluginExecutor::invoke`].
#[derive(Debug)]
pub struct InvocationOutput {
    pub data: PluginData<serde_json::Value>,
    pub events: PluginData<Vec<EmittedPluginEvent>>,
}

/// Outbound execution port for inspecting and invoking server plugins.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait PluginExecutor: Send + Sync {
    async fn describe(
        &self,
        identity: &PluginIdentity,
    ) -> Result<PluginData<PluginApiManifest>, PluginExecutorError>;

    async fn invoke(
        &self,
        invocation: PluginInvocation,
        runtime: Arc<dyn CanopyPluginRuntime>,
    ) -> Result<InvocationOutput, PluginExecutorError>;
}

pub struct PluginService {
    plugins: Arc<dyn PluginRepository>,
    users: Arc<dyn UserRepository>,
    authorization: Arc<AuthorizationService>,
    events: Arc<dyn EventBus>,
    acp: Arc<dyn AcpEventProcessor>,
    executor: Arc<dyn PluginExecutor>,
    manifests: MokaCache<PluginIdentity, Arc<PluginApiManifest>>,
    config: PluginServiceConfig,
}

impl PluginService {
    pub fn new(
        plugins: Arc<dyn PluginRepository>,
        users: Arc<dyn UserRepository>,
        authorization: Arc<AuthorizationService>,
        events: Arc<dyn EventBus>,
        acp: Arc<dyn AcpEventProcessor>,
        executor: Arc<dyn PluginExecutor>,
        config: PluginServiceConfig,
    ) -> Self {
        let manifests = MokaCache::new(config.manifest_cache_capacity.get() as u64);

        Self {
            plugins,
            users,
            authorization,
            events,
            acp,
            executor,
            manifests,
            config,
        }
    }

    /// Authorizes access to `instance_id` and returns its cached API manifest.
    pub async fn describe_instance(
        &self,
        principal: &crate::authn::AuthenticatedPrincipal,
        instance_id: PluginInstanceId,
    ) -> Result<DescribedPluginInstance, PluginServiceError> {
        let instance = self
            .load_authorized_instance(principal, instance_id)
            .await?;

        let manifest = self.describe_plugin(&instance.identity).await?;

        Ok(DescribedPluginInstance {
            plugin: instance.into(),
            manifest,
        })
    }

    /// Loads and caches the API manifest for `identity` in memory.
    pub async fn describe_plugin(
        &self,
        identity: &PluginIdentity,
    ) -> Result<Arc<PluginApiManifest>, PluginServiceError> {
        self.manifests
            .try_get_with(identity.clone(), async {
                let data = self.executor.describe(identity).await?;

                data.validate(self.config.max_payload_bytes)?;

                Ok::<_, PluginServiceError>(Arc::new(data.value))
            })
            .await
            .map_err(|error| {
                Arc::try_unwrap(error)
                    .unwrap_or_else(|shared| PluginServiceError::clone_shared(&shared))
            })
    }

    pub async fn execute_rpc(
        &self,
        principal: &crate::authn::AuthenticatedPrincipal,
        instance_id: PluginInstanceId,
        request: RpcRequest,
    ) -> Result<serde_json::Value, PluginServiceError> {
        let tenant_id = principal.tenant_id;
        let user_id = principal.user_id;

        let args = request.data.to_string();

        args.validate(self.config.max_payload_bytes)?;

        let instance = self
            .load_authorized_instance(principal, instance_id)
            .await?;

        let mut transaction = self.plugins.begin_transaction(tenant_id, user_id).await?;

        let path = transaction
            .access(instance_id, AccessScope::Ancestors)
            .await?;

        if AuthorizationService::evaluate_access(&path, AccessScope::Ancestors).is_err() {
            if let Err(rollback_error) = transaction.rollback().await {
                tracing::warn!(%rollback_error, "failed to roll back unauthorized plugin transaction");
            }

            return Err(PluginServiceError::PluginInstanceNotFound);
        }

        let runtime = Arc::new(TransactionalPluginRuntime::new(
            tenant_id,
            instance.id,
            self.users.clone(),
            self.authorization.clone(),
            transaction,
        ));

        let runtime_port: Arc<dyn CanopyPluginRuntime> = runtime.clone();

        let invocation = PluginInvocation {
            tenant_id,
            user_id,
            instance,
            function: request.function,
            args,
        };

        let outcome = self.executor.invoke(invocation, runtime_port).await;

        let (mut transaction, pending_sessions) = Arc::into_inner(runtime)
            .ok_or_else(|| {
                PluginServiceError::InternalEngineError(anyhow::anyhow!(
                    "plugin runtime still referenced after invocation completed"
                ))
            })?
            .into_parts();

        let validated = outcome
            .validate(self.config.max_payload_bytes)
            .and_then(|()| outcome.map_err(PluginServiceError::from));

        match validated {
            Ok(output) => {
                let data = output.data.value;
                let emitted_events = output.events.value;

                let instance_policy = if emitted_events
                    .iter()
                    .any(|published| published.access == PluginPolicy::Inherited)
                {
                    match transaction.effective_policy(instance_id).await {
                        Ok(policy) => Some(policy),
                        Err(error) => {
                            if let Err(rollback_error) = transaction.rollback().await {
                                tracing::warn!(%rollback_error, "failed to roll back plugin transaction");
                            }

                            return Err(error.into());
                        }
                    }
                } else {
                    None
                };

                transaction.commit().await?;

                for pending in pending_sessions {
                    if let Err(error) = self
                        .acp
                        .start_session(
                            tenant_id,
                            pending.session_id,
                            user_id,
                            pending.prompt,
                            pending.context,
                        )
                        .await
                    {
                        tracing::warn!(tenant_id = %tenant_id, %instance_id, %error, "acp session start was not dispatched");
                    }
                }

                let source = EventSource::PluginInstance { instance_id };

                for emitted in emitted_events {
                    let access = match (&emitted.access, &instance_policy) {
                        (PluginPolicy::Inherited, Some(policy)) => policy.clone(),
                        _ => emitted.access,
                    };

                    let published = EventBusMessage {
                        event: Event {
                            name: emitted.name.clone(),
                            source,
                            payload: emitted.payload.clone(),
                        },
                        access: access.clone(),
                    };

                    if let Err(error) = self.events.publish(tenant_id, published).await {
                        tracing::warn!(tenant_id = %tenant_id, ?source, %error, "plugin event was not published");
                    }

                    if let Err(error) = self
                        .acp
                        .on_plugin_event(
                            tenant_id,
                            instance_id,
                            user_id,
                            emitted.name,
                            emitted.payload,
                            access,
                        )
                        .await
                    {
                        tracing::warn!(tenant_id = %tenant_id, %instance_id, %error, "acp event delivery was not dispatched");
                    }
                }

                Ok(data)
            }
            Err(error) => {
                if let Err(rollback_error) = transaction.rollback().await {
                    tracing::warn!(%rollback_error, "failed to roll back plugin transaction");
                }

                Err(error)
            }
        }
    }

    async fn load_authorized_instance(
        &self,
        principal: &crate::authn::AuthenticatedPrincipal,
        instance_id: PluginInstanceId,
    ) -> Result<PluginInstance, PluginServiceError> {
        self.authorization
            .authorize(principal, &AccessRequirement::PluginInstance(instance_id))
            .await?;

        self.plugins
            .get_instance(principal.tenant_id, instance_id)
            .await?
            .ok_or(PluginServiceError::PluginInstanceNotFound)
    }
}

#[cfg(test)]
mod tests;
