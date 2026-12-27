use std::{num::NonZeroU16, sync::Arc};

use async_trait::async_trait;
use canopy_live_crdt::LiveOp;
use canopy_protocol::{
    AcpSessionId, JsonObject, LiveObjectId, LiveObjectKind, LiveObjectName, PluginApiManifest,
    PluginDigest, PluginName, PluginVersion,
    rpc::{PluginStatus, RpcRequest},
};
use canopy_server_repositories::{
    idempotency::{IdempotencyRepository, IdempotencyResponse, IdempotencyScope},
    live_object::{LiveObjectPage, LiveObjectQuery, LiveObjectRecord},
    plugin::{
        AccessScope, ChildPage, ChildQuery, CompositeKey, NewPluginInstance, Object, ObjectPage,
        PluginInstance, PluginPolicy, PluginRepository, PluginRepositoryError,
        PluginRepositoryTransaction, Put, Query,
    },
    tenant::TenantId,
    users::{UserId, UserMembershipFilter, UserQuery, UserRepository, UserRepositoryError},
};
use chrono::Utc;
use tokio::sync::Notify;

use crate::{
    acp::{NewAgentSession, tasks::AcpStartSessionTask},
    authz::{AccessRequirement, AuthorizationError, AuthorizationService},
    idempotency::{
        ExecutedWork, IdempotencyConfig, IdempotentExecutionError, IdempotentOutcome,
        IdempotentRequest, WorkError,
    },
    live::{DEFAULT_MAX_DOCUMENT_BYTES, DEFAULT_MAX_UPDATE_BYTES, LiveObjectEffectTask},
    tasks::into_new_task,
};

pub use crate::user::UserProfile;
pub use canopy_server_repositories::{
    idempotency::InvalidIdempotencyKey,
    live_object::{
        LiveObjectCursor, LiveObjectPage as PluginLiveObjectPage,
        LiveObjectQuery as PluginLiveObjectQuery, LiveObjectRecord as PluginLiveObjectRecord,
    },
    plugin::{PluginDescription, PluginInstanceId},
    users::{UserCursor as InstanceUserCursor, UserKind, UserRole, UserStatus},
};

mod idempotency_key;
mod runtime;
pub mod tasks;
mod validation;

pub use idempotency_key::IdempotencyKey;
use runtime::TransactionalPluginRuntime;
use tasks::PluginEventTask;
use validation::ValidatePayload;

const DEFAULT_MAX_PAYLOAD_BYTES: usize = 1024 * 1024;

/// Filter and pagination options for listing users with access to a plugin instance.
#[derive(Debug, Clone)]
pub struct InstanceUserQuery {
    pub query: Option<String>,
    pub kinds: Vec<UserKind>,
    pub include_inactive: bool,
    pub after: Option<InstanceUserCursor>,
    pub limit: NonZeroU16,
}

/// One page of sanitized instance-accessible user profiles and its next cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceUserProfilePage {
    pub users: Vec<UserProfile>,
    pub next: Option<InstanceUserCursor>,
}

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

/// Service-level limits for [`PluginService`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PluginServiceConfig {
    pub max_payload_bytes: usize,
    pub max_live_update_bytes: usize,
    pub max_live_document_bytes: usize,
    pub idempotency: IdempotencyConfig,
}

impl PluginServiceConfig {
    #[must_use]
    pub fn with_max_payload_bytes(self, max_payload_bytes: usize) -> Self {
        Self {
            max_payload_bytes,
            ..self
        }
    }

    #[must_use]
    pub fn with_max_live_update_bytes(self, max_live_update_bytes: usize) -> Self {
        Self {
            max_live_update_bytes,
            ..self
        }
    }

    #[must_use]
    pub fn with_max_live_document_bytes(self, max_live_document_bytes: usize) -> Self {
        Self {
            max_live_document_bytes,
            ..self
        }
    }

    #[must_use]
    pub fn with_idempotency(self, idempotency: IdempotencyConfig) -> Self {
        Self {
            idempotency,
            ..self
        }
    }
}

impl Default for PluginServiceConfig {
    fn default() -> Self {
        Self {
            max_payload_bytes: DEFAULT_MAX_PAYLOAD_BYTES,
            max_live_update_bytes: DEFAULT_MAX_UPDATE_BYTES,
            max_live_document_bytes: DEFAULT_MAX_DOCUMENT_BYTES,
            idempotency: IdempotencyConfig::default(),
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
        match error {
            UserRepositoryError::InvalidRequest(error) => Self::InvalidArgument(error.to_string()),
            other => Self::Engine(other.into()),
        }
    }
}

impl From<UserRepositoryError> for PluginServiceError {
    fn from(error: UserRepositoryError) -> Self {
        match error {
            UserRepositoryError::InvalidRequest(error) => Self::InvalidRequest(error.to_string()),
            other => Self::InternalEngineError(other.into()),
        }
    }
}

pub(super) fn membership_filter_for_policy(
    policy: PluginPolicy,
) -> Result<Option<UserMembershipFilter>, anyhow::Error> {
    match policy {
        PluginPolicy::Public => Ok(None),
        PluginPolicy::Membership { users, groups } => {
            Ok(Some(UserMembershipFilter { users, groups }))
        }
        PluginPolicy::Inherited => anyhow::bail!("resolved policy cannot be inherited"),
    }
}

/// Parameters for creating a LiveObject from a server plugin.
#[derive(Debug, Clone)]
pub struct NewLiveObjectInput {
    pub name: Option<LiveObjectName>,
    pub kind: LiveObjectKind,
    pub initial: Vec<LiveOp>,
}

/// Parameters for fetching or creating a named LiveObject from a server plugin.
#[derive(Debug, Clone)]
pub struct NewNamedLiveObjectInput {
    pub name: LiveObjectName,
    pub kind: LiveObjectKind,
    pub initial: Vec<LiveOp>,
}

/// Materialized JSON snapshot returned to a server plugin by `readLiveObject`.
#[derive(Debug, Clone)]
pub struct LiveObjectReadResult {
    pub id: LiveObjectId,
    pub seq: u64,
    pub value: serde_json::Value,
}

/// Result returned to a server plugin by `mutateLiveObject`.
#[derive(Debug, Clone)]
pub struct LiveObjectMutateResult {
    pub seq: u64,
    pub created_tree_nodes: std::collections::HashMap<String, String>,
}

/// Installed plugin metadata returned to server plugins by `listInstalledPlugins`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledPluginSummary {
    pub name: PluginName,
    pub version: PluginVersion,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub config_schema: Option<serde_json::Value>,
}

impl From<canopy_server_repositories::plugin::InstalledPlugin> for InstalledPluginSummary {
    fn from(plugin: canopy_server_repositories::plugin::InstalledPlugin) -> Self {
        Self {
            name: plugin.name,
            version: plugin.version,
            display_name: plugin.display_name,
            description: plugin.description,
            config_schema: plugin.config_schema,
        }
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

    async fn get_user(&self, id: UserId) -> Result<Option<UserProfile>, PluginRuntimeError>;

    async fn get_users(&self, ids: Vec<UserId>) -> Result<Vec<UserProfile>, PluginRuntimeError>;

    async fn list_users(
        &self,
        query: InstanceUserQuery,
    ) -> Result<InstanceUserProfilePage, PluginRuntimeError>;

    async fn describe_plugin(
        &self,
        name: PluginName,
    ) -> Result<Option<PluginApiManifest>, PluginRuntimeError>;

    async fn list_installed_plugins(
        &self,
    ) -> Result<Vec<InstalledPluginSummary>, PluginRuntimeError>;

    async fn create_live_object(
        &self,
        input: NewLiveObjectInput,
    ) -> Result<LiveObjectRecord, PluginRuntimeError>;

    async fn get_or_create_live_object(
        &self,
        input: NewNamedLiveObjectInput,
    ) -> Result<LiveObjectRecord, PluginRuntimeError>;

    async fn get_live_object(
        &self,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectRecord>, PluginRuntimeError>;

    async fn get_live_object_by_name(
        &self,
        name: LiveObjectName,
    ) -> Result<Option<LiveObjectRecord>, PluginRuntimeError>;

    async fn list_live_objects(
        &self,
        query: LiveObjectQuery,
    ) -> Result<LiveObjectPage, PluginRuntimeError>;

    async fn delete_live_object(
        &self,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectRecord>, PluginRuntimeError>;

    async fn read_live_object(
        &self,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectReadResult>, PluginRuntimeError>;

    async fn mutate_live_object(
        &self,
        id: LiveObjectId,
        ops: Vec<LiveOp>,
    ) -> Result<LiveObjectMutateResult, PluginRuntimeError>;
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
    #[error("{0}")]
    InvalidRequest(String),
    #[error("plugin does not contain server module")]
    MissingServerModule,
    #[error("RPC payload exceeds maximum allowed size")]
    PayloadTooLarge,
    #[error("a request with this idempotency key is already in progress")]
    IdempotencyConflict,
    #[error("idempotency key was already used with a different request payload")]
    IdempotencyKeyMismatch,
    #[error(transparent)]
    PluginError(#[from] PluginStatus),
    #[error("internal engine error: {0}")]
    InternalEngineError(#[source] anyhow::Error),
    #[error("plugin fault: {0}")]
    PluginFault(#[source] anyhow::Error),
    #[error("plugin execution timed out")]
    Timeout,
}

impl From<IdempotentExecutionError<PluginServiceError>> for PluginServiceError {
    fn from(value: IdempotentExecutionError<PluginServiceError>) -> Self {
        match value {
            IdempotentExecutionError::Conflict => Self::IdempotencyConflict,
            IdempotentExecutionError::PayloadMismatch => Self::IdempotencyKeyMismatch,
            IdempotentExecutionError::Storage(error) => Self::InternalEngineError(error),
            IdempotentExecutionError::Work(error) => error,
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
        match value {
            PluginRepositoryError::NotFound => Self::PluginInstanceNotFound,
            PluginRepositoryError::InvalidRequest(error) => Self::InvalidRequest(error.to_string()),
            other => Self::InternalEngineError(other.into()),
        }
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
    pub digest: PluginDigest,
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

/// Outbound port for inspecting a server plugin's API manifest.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait PluginDescriber: Send + Sync {
    async fn describe(
        &self,
        digest: &PluginDigest,
    ) -> Result<PluginData<Arc<PluginApiManifest>>, PluginExecutorError>;

    async fn describe_source(
        &self,
        script: &[u8],
    ) -> Result<PluginData<Arc<PluginApiManifest>>, PluginExecutorError>;
}

/// Outbound execution port for invoking server plugins.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait PluginExecutor: Send + Sync {
    async fn invoke(
        &self,
        invocation: PluginInvocation,
        runtime: Arc<dyn CanopyPluginRuntime>,
    ) -> Result<InvocationOutput, PluginExecutorError>;
}

struct TransactionalInvocation {
    transaction: Box<dyn PluginRepositoryTransaction>,
    response: serde_json::Value,
    enqueued_tasks: bool,
}

impl From<TransactionalInvocation> for ExecutedWork<Box<dyn PluginRepositoryTransaction>, bool> {
    fn from(value: TransactionalInvocation) -> Self {
        Self {
            transaction: value.transaction,
            response: value.response,
            post_commit: value.enqueued_tasks,
        }
    }
}

impl From<PluginServiceError>
    for WorkError<Box<dyn PluginRepositoryTransaction>, PluginServiceError>
{
    fn from(error: PluginServiceError) -> Self {
        match error {
            PluginServiceError::PluginError(status) => match serde_json::to_value(&status) {
                Ok(response) => Self::Cached {
                    transaction: None,
                    response,
                    error: PluginServiceError::PluginError(status),
                },
                Err(serialize_error) => Self::Retryable {
                    transaction: None,
                    error: PluginServiceError::InternalEngineError(serialize_error.into()),
                },
            },
            other => Self::Retryable {
                transaction: None,
                error: other,
            },
        }
    }
}

pub struct PluginService {
    plugins: Arc<dyn PluginRepository>,
    idempotency: Arc<dyn IdempotencyRepository>,
    users: Arc<dyn UserRepository>,
    authorization: Arc<AuthorizationService>,
    executor: Arc<dyn PluginExecutor>,
    describer: Arc<dyn PluginDescriber>,
    task_wakeup: Option<Arc<Notify>>,
    config: PluginServiceConfig,
}

impl PluginService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        plugins: Arc<dyn PluginRepository>,
        idempotency: Arc<dyn IdempotencyRepository>,
        users: Arc<dyn UserRepository>,
        authorization: Arc<AuthorizationService>,
        executor: Arc<dyn PluginExecutor>,
        describer: Arc<dyn PluginDescriber>,
        task_wakeup: Option<Arc<Notify>>,
        config: PluginServiceConfig,
    ) -> Self {
        Self {
            plugins,
            idempotency,
            users,
            authorization,
            executor,
            describer,
            task_wakeup,
            config,
        }
    }

    /// Authorizes access to `instance_id` and returns its API manifest.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, %instance_id)
    )]
    pub async fn describe_instance(
        &self,
        principal: &crate::authn::AuthenticatedPrincipal,
        instance_id: PluginInstanceId,
    ) -> Result<DescribedPluginInstance, PluginServiceError> {
        let instance = self
            .load_authorized_instance(principal, instance_id)
            .await?;

        let installed = self
            .plugins
            .get_installed_plugin(principal.tenant_id, &instance.plugin)
            .await?
            .ok_or_else(|| {
                PluginServiceError::PluginFault(anyhow::anyhow!(
                    "plugin {} is not installed",
                    instance.plugin
                ))
            })?;

        let manifest = self.describe_plugin(&installed.digest).await?;

        Ok(DescribedPluginInstance {
            plugin: PluginDescription {
                instance_id: instance.id,
                name: installed.name,
                version: installed.version,
            },
            manifest,
        })
    }

    /// Loads and validates the API manifest for `digest`.
    #[tracing::instrument(skip_all, level = "debug", fields(%digest))]
    pub async fn describe_plugin(
        &self,
        digest: &PluginDigest,
    ) -> Result<Arc<PluginApiManifest>, PluginServiceError> {
        let data = self.describer.describe(digest).await?;

        data.validate(self.config.max_payload_bytes)?;

        Ok(data.value)
    }

    /// Lists sanitized profiles for users permitted by the effective policy of `instance_id`.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, %instance_id)
    )]
    pub async fn list_instance_users(
        &self,
        principal: &crate::authn::AuthenticatedPrincipal,
        instance_id: PluginInstanceId,
        query: InstanceUserQuery,
    ) -> Result<InstanceUserProfilePage, PluginServiceError> {
        self.load_authorized_instance(principal, instance_id)
            .await?;

        let policy = self
            .plugins
            .effective_policy(principal.tenant_id, instance_id)
            .await?;

        let membership = membership_filter_for_policy(policy)
            .map_err(PluginServiceError::InternalEngineError)?;

        let page = self
            .users
            .query(
                principal.tenant_id,
                UserQuery {
                    ids: None,
                    membership,
                    search: query.query,
                    kinds: query.kinds,
                    include_inactive: query.include_inactive,
                    after: query.after,
                    limit: query.limit,
                },
            )
            .await?;

        Ok(InstanceUserProfilePage {
            users: page.users.into_iter().map(Into::into).collect(),
            next: page.next,
        })
    }

    #[tracing::instrument(
        skip_all,
        fields(
            tenant_id = %principal.tenant_id,
            user_id = %principal.user_id,
            %instance_id,
            function = %request.function,
        )
    )]
    pub async fn execute_rpc(
        &self,
        principal: &crate::authn::AuthenticatedPrincipal,
        instance_id: PluginInstanceId,
        request: RpcRequest,
        idempotency_key: IdempotencyKey,
    ) -> Result<serde_json::Value, PluginServiceError> {
        let tenant_id = principal.tenant_id;
        let user_id = principal.user_id;

        let args = request.data.to_string();

        args.validate(self.config.max_payload_bytes)?;

        let instance = self
            .load_authorized_instance(principal, instance_id)
            .await?;

        let installed = self
            .plugins
            .get_installed_plugin(tenant_id, &instance.plugin)
            .await?
            .ok_or_else(|| {
                PluginServiceError::PluginFault(anyhow::anyhow!(
                    "plugin {} is not installed",
                    instance.plugin
                ))
            })?;

        let scope = IdempotencyScope {
            tenant_id,
            user_id,
            plugin_instance_id: instance_id,
            key: idempotency_key.into(),
        };

        let idempotent = IdempotentRequest::new(
            self.idempotency.as_ref(),
            &scope,
            &request,
            self.config.idempotency,
        );

        let invocation = PluginInvocation {
            tenant_id,
            user_id,
            instance,
            digest: installed.digest,
            function: request.function,
            args,
        };

        match idempotent
            .run(|| async {
                self.invoke_transactional(invocation)
                    .await
                    .map(Into::into)
                    .map_err(Into::into)
            })
            .await?
        {
            IdempotentOutcome::Replayed(IdempotencyResponse::Ok(data)) => Ok(data),
            IdempotentOutcome::Replayed(IdempotencyResponse::Error(value)) => {
                let status = serde_json::from_value(value)
                    .map_err(|error| PluginServiceError::InternalEngineError(error.into()))?;

                Err(PluginServiceError::PluginError(status))
            }
            IdempotentOutcome::Executed {
                response,
                post_commit: enqueued_tasks,
            } => {
                if enqueued_tasks && let Some(wakeup) = &self.task_wakeup {
                    wakeup.notify_one();
                }

                Ok(response)
            }
        }
    }

    async fn invoke_transactional(
        &self,
        invocation: PluginInvocation,
    ) -> Result<TransactionalInvocation, PluginServiceError> {
        let tenant_id = invocation.tenant_id;
        let user_id = invocation.user_id;
        let instance_id = invocation.instance.id;

        let mut transaction = self.plugins.begin_transaction(tenant_id, user_id).await?;

        let path = match transaction
            .access(instance_id, AccessScope::Ancestors)
            .await
        {
            Ok(path) => path,
            Err(error) => {
                rollback_plugin_transaction(transaction).await;

                return Err(error.into());
            }
        };

        if AuthorizationService::evaluate_access(&path, AccessScope::Ancestors).is_err() {
            rollback_plugin_transaction(transaction).await;

            return Err(PluginServiceError::PluginInstanceNotFound);
        }

        let runtime = Arc::new(TransactionalPluginRuntime::new(
            instance_id,
            transaction,
            self.describer.clone(),
            self.config.max_payload_bytes,
            self.config.max_live_update_bytes,
            self.config.max_live_document_bytes,
        ));

        let runtime_port: Arc<dyn CanopyPluginRuntime> = runtime.clone();

        let outcome = self.executor.invoke(invocation, runtime_port).await;

        let (mut transaction, pending_sessions, pending_live_effects) = Arc::into_inner(runtime)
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
                            rollback_plugin_transaction(transaction).await;

                            return Err(error.into());
                        }
                    }
                } else {
                    None
                };

                let now = Utc::now();

                let mut tasks = Vec::with_capacity(
                    pending_sessions.len() + emitted_events.len() + pending_live_effects.len(),
                );

                for pending in pending_sessions {
                    let task = AcpStartSessionTask {
                        session_id: pending.session_id,
                        triggered_by: user_id,
                        prompt: pending.prompt,
                        context: pending.context,
                    };

                    match into_new_task(tenant_id, &task, now) {
                        Ok(new_task) => tasks.push(new_task),
                        Err(error) => {
                            rollback_plugin_transaction(transaction).await;

                            return Err(PluginServiceError::InternalEngineError(error.into()));
                        }
                    }
                }

                for emitted in emitted_events {
                    let access = match (&emitted.access, &instance_policy) {
                        (PluginPolicy::Inherited, Some(policy)) => policy.clone(),
                        _ => emitted.access,
                    };

                    let task = PluginEventTask {
                        instance_id,
                        triggered_by: user_id,
                        name: emitted.name,
                        payload: emitted.payload,
                        access,
                    };

                    match into_new_task(tenant_id, &task, now) {
                        Ok(new_task) => tasks.push(new_task),
                        Err(error) => {
                            rollback_plugin_transaction(transaction).await;

                            return Err(PluginServiceError::InternalEngineError(error.into()));
                        }
                    }
                }

                for effect in pending_live_effects {
                    let task = match effect {
                        runtime::PendingLiveEffect::Update {
                            object_id,
                            seq,
                            update_bytes,
                        } => LiveObjectEffectTask::Update {
                            live_object_id: object_id,
                            seq,
                            author_id: user_id,
                            update_bytes,
                        },
                        runtime::PendingLiveEffect::Control { object_id, event } => {
                            LiveObjectEffectTask::Control {
                                live_object_id: object_id,
                                event,
                            }
                        }
                    };

                    match into_new_task(tenant_id, &task, now) {
                        Ok(new_task) => tasks.push(new_task),
                        Err(error) => {
                            rollback_plugin_transaction(transaction).await;

                            return Err(PluginServiceError::InternalEngineError(error.into()));
                        }
                    }
                }

                let enqueued_tasks = !tasks.is_empty();

                if enqueued_tasks && let Err(error) = transaction.enqueue_tasks(tasks).await {
                    rollback_plugin_transaction(transaction).await;

                    return Err(error.into());
                }

                Ok(TransactionalInvocation {
                    transaction,
                    response: data,
                    enqueued_tasks,
                })
            }
            Err(error) => {
                rollback_plugin_transaction(transaction).await;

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

async fn rollback_plugin_transaction(transaction: Box<dyn PluginRepositoryTransaction>) {
    if let Err(rollback_error) = transaction.rollback().await {
        tracing::warn!(%rollback_error, "failed to roll back plugin transaction");
    }
}

#[cfg(test)]
mod tests;
