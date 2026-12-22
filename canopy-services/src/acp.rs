//! Agent Client Protocol (ACP) domain types, dispatch port, and service.

use async_trait::async_trait;
pub use canopy_acp::{
    AcpClient, AcpClientError, AcpEndpoint, AgentEventStream, AgentStreamMessage, ContentBlock,
    HttpHeader, McpServer, McpServerHttp, SessionId, SessionUpdate,
};
use canopy_protocol::{
    AcpSessionId, AcpSubscriptionId, ApiScope, JsonObject, PluginInstanceId, PluginPolicy,
    TenantId, UserId,
};
use canopy_server_repositories::{
    acp_session::{AcpSession, AcpSessionRepositoryError, AcpSessionState, AcpSessionSubscription},
    users::{User, UserDetails, UserRepositoryError, UserStatus},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    authn::AuthenticatedPrincipal,
    authz::{AuthorizationError, AuthorizationService},
    tenant::{AccountDescription, AccountName, ManagedAccountRole},
    user::{CreateApiToken, IssuedApiToken, UserService, UserServiceError},
};

mod agent_system_prompt;
mod agent_transport;
mod config;
mod service;

pub use agent_system_prompt::{AgentSystemPrompt, InvalidAgentSystemPrompt};
pub use agent_transport::{AgentTransport, InvalidAgentTransport};
pub use config::{AcpServiceConfig, AcpServiceConfigBuilder, AgentTransportPolicy};
pub use service::AcpService;

/// Event subscription filter for waking an ACP agent session on matching plugin events.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpEventSubscription {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<JsonObject>,
}

/// Parameters for creating a new ACP agent session from a plugin invocation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NewAgentSession {
    pub agent_id: UserId,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<serde_json::Value>,
    #[serde(default)]
    pub subscriptions: Vec<AcpEventSubscription>,
}

/// Lifecycle status of an ACP session for API consumers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpSessionStatus {
    Creating,
    Ready,
    Failed,
}

/// Summary metadata for an ACP session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpSessionSummary {
    pub id: AcpSessionId,
    pub agent_user_id: UserId,
    pub status: AcpSessionStatus,
    pub created_at: DateTime<Utc>,
}

impl From<AcpSession> for AcpSessionSummary {
    fn from(value: AcpSession) -> Self {
        let status = match value.state {
            AcpSessionState::Creating => AcpSessionStatus::Creating,
            AcpSessionState::Ready { .. } => AcpSessionStatus::Ready,
            AcpSessionState::Failed => AcpSessionStatus::Failed,
        };

        Self {
            id: value.id,
            agent_user_id: value.agent_user_id,
            status,
            created_at: value.created_at,
        }
    }
}

/// Summary metadata for an ACP session event subscription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpSubscriptionSummary {
    pub id: AcpSubscriptionId,
    pub plugin_instance_id: PluginInstanceId,
    pub event_name: Option<String>,
    pub filter: Option<JsonObject>,
    pub created_at: DateTime<Utc>,
}

impl From<AcpSessionSubscription> for AcpSubscriptionSummary {
    fn from(value: AcpSessionSubscription) -> Self {
        Self {
            id: value.id,
            plugin_instance_id: value.plugin_instance_id,
            event_name: value.event_name,
            filter: value.filter,
            created_at: value.created_at,
        }
    }
}

/// Agent user record within a tenant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub id: UserId,
    pub display_name: String,
    pub description: Option<String>,
    pub system_prompt: Option<AgentSystemPrompt>,
    pub transport: AgentTransport,
    pub role: ManagedAccountRole,
    pub status: UserStatus,
    pub created_by: Option<UserId>,
    pub created_at: DateTime<Utc>,
}

impl TryFrom<User> for Agent {
    type Error = anyhow::Error;

    fn try_from(user: User) -> anyhow::Result<Self> {
        let UserDetails::Agent(details) = user.details else {
            return Err(anyhow::anyhow!("user is not an agent"));
        };

        let system_prompt = details
            .system_prompt
            .map(AgentSystemPrompt::try_from)
            .transpose()?;

        Ok(Self {
            id: user.id,
            display_name: user.display_name,
            description: details.description,
            system_prompt,
            transport: details.transport.try_into()?,
            role: user.role.try_into()?,
            status: user.status,
            created_by: details.created_by,
            created_at: user.created_at,
        })
    }
}

/// Parameters for creating an agent user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateAgent {
    pub display_name: AccountName,
    pub description: Option<AccountDescription>,
    pub system_prompt: Option<AgentSystemPrompt>,
    pub transport: AgentTransport,
    pub role: ManagedAccountRole,
}

/// Parameters for updating an agent user.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateAgent {
    pub display_name: Option<AccountName>,
    pub description: Option<Option<AccountDescription>>,
    pub system_prompt: Option<Option<AgentSystemPrompt>>,
    pub transport: Option<AgentTransport>,
    pub role: Option<ManagedAccountRole>,
    pub status: Option<UserStatus>,
}

#[derive(Debug, thiserror::Error)]
pub enum AcpServiceError {
    #[error("agent or session was not found")]
    NotFound,
    #[error("access denied")]
    Forbidden,
    #[error("credential lacks required scope: {0}")]
    InsufficientScope(ApiScope),
    #[error(transparent)]
    InvalidAgentTransport(#[from] InvalidAgentTransport),
    #[error("agent update conflicted")]
    Conflict,
    #[error("agent transport error: {0}")]
    Transport(#[source] anyhow::Error),
    #[error("internal acp service error: {0}")]
    Internal(#[source] anyhow::Error),
}

impl From<AcpSessionRepositoryError> for AcpServiceError {
    fn from(error: AcpSessionRepositoryError) -> Self {
        match error {
            AcpSessionRepositoryError::NotFound => Self::NotFound,
            AcpSessionRepositoryError::TransactionConflict => Self::Internal(error.into()),
            AcpSessionRepositoryError::Storage(error) => Self::Internal(error),
        }
    }
}

impl From<UserRepositoryError> for AcpServiceError {
    fn from(error: UserRepositoryError) -> Self {
        match error {
            UserRepositoryError::NotFound => Self::NotFound,
            UserRepositoryError::TransactionConflict => Self::Conflict,
            other => Self::Internal(other.into()),
        }
    }
}

impl From<UserServiceError> for AcpServiceError {
    fn from(error: UserServiceError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<AuthorizationError> for AcpServiceError {
    fn from(error: AuthorizationError) -> Self {
        match error {
            AuthorizationError::Forbidden => Self::Forbidden,
            AuthorizationError::InsufficientScope(scope) => Self::InsufficientScope(scope),
            AuthorizationError::Internal(error) => Self::Internal(error),
        }
    }
}

impl From<AcpClientError> for AcpServiceError {
    fn from(error: AcpClientError) -> Self {
        match error {
            AcpClientError::SessionNotFound(_) => Self::NotFound,
            AcpClientError::Unavailable(error) => Self::Transport(error),
            AcpClientError::InvalidEndpoint(error)
            | AcpClientError::Unauthorized(error)
            | AcpClientError::Protocol(error) => Self::Internal(error),
        }
    }
}

impl From<AcpDispatchError> for AcpServiceError {
    fn from(error: AcpDispatchError) -> Self {
        Self::Internal(error.into())
    }
}

/// Operation performed by a pre-approved [`AcpDispatch`] job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpDispatchKind {
    StartSession,
    Prompt,
}

/// Pre-approved ACP work item dispatched asynchronously to an [`AcpDispatcher`].
#[derive(Debug, Clone, PartialEq)]
pub struct AcpDispatch {
    pub tenant_id: TenantId,
    pub session_id: AcpSessionId,
    pub endpoint: AcpEndpoint,
    pub mcp_servers: Vec<McpServer>,
    pub prompt: Vec<ContentBlock>,
    pub kind: AcpDispatchKind,
}

#[derive(Debug, thiserror::Error)]
pub enum AcpDispatchError {
    #[error("acp dispatch failed: {0}")]
    Internal(#[source] anyhow::Error),
}

/// Outbound port for issuing ephemeral session-bound MCP API tokens for agent users.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait AcpTokenIssuer: Send + Sync {
    async fn issue_agent_token(
        &self,
        tenant_id: TenantId,
        agent: &User,
        created_by: Option<UserId>,
        acp_session_id: AcpSessionId,
        request: CreateApiToken,
    ) -> Result<IssuedApiToken, UserServiceError>;
}

#[async_trait]
impl AcpTokenIssuer for UserService {
    async fn issue_agent_token(
        &self,
        tenant_id: TenantId,
        agent: &User,
        created_by: Option<UserId>,
        acp_session_id: AcpSessionId,
        request: CreateApiToken,
    ) -> Result<IssuedApiToken, UserServiceError> {
        self.issue_api_token_for_user(tenant_id, agent, created_by, Some(acp_session_id), request)
            .await
    }
}

/// Outbound port for authorizing ACP management, subscription, and event delivery operations.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait AcpAuthorizer: Send + Sync {
    async fn authorize_tenant_manager(
        &self,
        principal: &AuthenticatedPrincipal,
        scope: ApiScope,
    ) -> Result<(), AuthorizationError>;

    async fn authorize_plugin_instance(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        instance_id: PluginInstanceId,
    ) -> Result<(), AuthorizationError>;

    async fn authorize_policy(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        policy: &PluginPolicy,
    ) -> Result<(), AuthorizationError>;
}

#[async_trait]
impl AcpAuthorizer for AuthorizationService {
    async fn authorize_tenant_manager(
        &self,
        principal: &AuthenticatedPrincipal,
        scope: ApiScope,
    ) -> Result<(), AuthorizationError> {
        AuthorizationService::authorize_tenant_manager(self, principal, scope).await
    }

    async fn authorize_plugin_instance(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        instance_id: PluginInstanceId,
    ) -> Result<(), AuthorizationError> {
        self.authorize_user_plugin_instance(tenant_id, user_id, instance_id)
            .await
    }

    async fn authorize_policy(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        policy: &PluginPolicy,
    ) -> Result<(), AuthorizationError> {
        self.authorize_user_policy(tenant_id, user_id, policy).await
    }
}

/// Outbound port for executing pre-approved ACP session work asynchronously.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait AcpDispatcher: Send + Sync {
    async fn dispatch(&self, work: AcpDispatch) -> Result<(), AcpDispatchError>;
}

/// Post-commit trigger invoked by [`crate::rpc::PluginService`] to start ACP sessions and notify of plugin events.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait AcpEventProcessor: Send + Sync {
    async fn start_session(
        &self,
        tenant_id: TenantId,
        session_id: AcpSessionId,
        triggered_by: UserId,
        prompt: String,
        context: Option<serde_json::Value>,
    ) -> Result<(), AcpServiceError>;

    async fn on_plugin_event(
        &self,
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        triggered_by: UserId,
        event_name: String,
        payload: serde_json::Value,
        access: PluginPolicy,
    ) -> Result<(), AcpServiceError>;
}
