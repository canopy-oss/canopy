use async_trait::async_trait;
pub use canopy_protocol::{AcpSessionId, AcpSubscriptionId};
use canopy_protocol::{JsonObject, PluginInstanceId, TenantId, UserId};
use chrono::{DateTime, Utc};

/// Lifecycle state of an ACP session mapping row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcpSessionState {
    Creating,
    Ready { remote_session_id: String },
    Failed,
}

/// Stored mapping between a Canopy session ID and a remote ACP session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpSession {
    pub tenant_id: TenantId,
    pub id: AcpSessionId,
    pub agent_user_id: UserId,
    pub state: AcpSessionState,
    pub created_at: DateTime<Utc>,
}

/// Parameters for creating a new ACP session row in `creating` state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAcpSession {
    pub id: AcpSessionId,
    pub agent_user_id: UserId,
}

/// Stored event subscription waking an ACP session when matching plugin events are emitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpSessionSubscription {
    pub tenant_id: TenantId,
    pub id: AcpSubscriptionId,
    pub session_id: AcpSessionId,
    pub plugin_instance_id: PluginInstanceId,
    pub event_name: Option<String>,
    pub filter: Option<JsonObject>,
    pub created_at: DateTime<Utc>,
}

/// Parameters for creating an ACP session event subscription.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAcpSessionSubscription {
    pub session_id: AcpSessionId,
    pub plugin_instance_id: PluginInstanceId,
    pub event_name: Option<String>,
    pub filter: Option<JsonObject>,
}

/// Filter criteria for listing ACP session event subscriptions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AcpSessionSubscriptionFilter {
    pub session_id: Option<AcpSessionId>,
    pub plugin_instance_id: Option<PluginInstanceId>,
    pub event_name: Option<String>,
}

/// An event subscription joined with its parent ACP session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedAcpSessionSubscription {
    pub session: AcpSession,
    pub subscription: AcpSessionSubscription,
}

#[derive(Debug, thiserror::Error)]
pub enum AcpSessionRepositoryError {
    #[error("acp session does not exist")]
    NotFound,
    #[error("acp session transaction conflicted")]
    TransactionConflict,
    #[error("acp session storage error: {0}")]
    Storage(#[source] anyhow::Error),
}

/// Persistence primitives for Canopy-to-remote ACP sessions and event subscriptions.
#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait AcpSessionRepository: Send + Sync {
    /// Creates a new ACP session in `creating` state with optional initial event subscriptions.
    async fn create(
        &self,
        tenant_id: TenantId,
        session: NewAcpSession,
        subscriptions: Vec<NewAcpSessionSubscription>,
    ) -> Result<AcpSession, AcpSessionRepositoryError>;

    /// Updates the lifecycle state of an ACP session.
    async fn update_state(
        &self,
        tenant_id: TenantId,
        id: AcpSessionId,
        state: AcpSessionState,
    ) -> Result<AcpSession, AcpSessionRepositoryError>;

    /// Fetches a session mapping by tenant and Canopy session ID.
    async fn get(
        &self,
        tenant_id: TenantId,
        id: AcpSessionId,
    ) -> Result<Option<AcpSession>, AcpSessionRepositoryError>;

    /// Lists sessions within `tenant_id`, optionally filtered by `agent_user_id`, newest first.
    async fn list(
        &self,
        tenant_id: TenantId,
        agent_user_id: Option<UserId>,
    ) -> Result<Vec<AcpSession>, AcpSessionRepositoryError>;

    /// Creates a new event subscription for an ACP session.
    async fn create_subscription(
        &self,
        tenant_id: TenantId,
        subscription: NewAcpSessionSubscription,
    ) -> Result<AcpSessionSubscription, AcpSessionRepositoryError>;

    /// Lists event subscriptions matching `filter`.
    async fn list_subscriptions(
        &self,
        tenant_id: TenantId,
        filter: AcpSessionSubscriptionFilter,
    ) -> Result<Vec<AcpSessionSubscription>, AcpSessionRepositoryError>;

    /// Finds subscriptions matching `(tenant_id, plugin_instance_id, event_name)` joined with their parent sessions.
    async fn find_matching_subscriptions(
        &self,
        tenant_id: TenantId,
        plugin_instance_id: PluginInstanceId,
        event_name: &str,
    ) -> Result<Vec<MatchedAcpSessionSubscription>, AcpSessionRepositoryError>;

    /// Deletes subscriptions owned by `session_id`, or a single subscription when `subscription_id` is provided.
    async fn delete_subscriptions(
        &self,
        tenant_id: TenantId,
        session_id: AcpSessionId,
        subscription_id: Option<AcpSubscriptionId>,
    ) -> Result<u64, AcpSessionRepositoryError>;
}
