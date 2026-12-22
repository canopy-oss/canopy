use async_trait::async_trait;
pub use canopy_protocol::{PluginInstanceId, TenantId, UserId, WebhookId};
use chrono::{DateTime, Utc};

/// Inbound webhook binding a secret token to a service account and plugin RPC method.
#[derive(Clone, PartialEq, Eq)]
pub struct Webhook {
    pub id: WebhookId,
    pub tenant_id: TenantId,
    pub user_id: UserId,
    pub plugin_instance_id: PluginInstanceId,
    pub function: String,
    pub name: String,
    pub token_prefix: String,
    pub token_hash: Vec<u8>,
    pub expires_at: Option<DateTime<Utc>>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub created_by: Option<UserId>,
}

impl std::fmt::Debug for Webhook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Webhook")
            .field("id", &self.id)
            .field("tenant_id", &self.tenant_id)
            .field("user_id", &self.user_id)
            .field("plugin_instance_id", &self.plugin_instance_id)
            .field("function", &self.function)
            .field("name", &self.name)
            .field("token_prefix", &self.token_prefix)
            .field("expires_at", &self.expires_at)
            .field("last_used_at", &self.last_used_at)
            .field("created_at", &self.created_at)
            .field("created_by", &self.created_by)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum WebhookRepositoryError {
    #[error("webhook transaction conflicted")]
    TransactionConflict,
    #[error("webhook or referenced resource was not found")]
    NotFound,
    #[error("webhook storage engine error: {0}")]
    EngineError(#[source] anyhow::Error),
}

#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait WebhookRepository: Send + Sync {
    async fn create(&self, webhook: Webhook) -> Result<Webhook, WebhookRepositoryError>;

    async fn find_by_hash(
        &self,
        token_hash: &[u8],
    ) -> Result<Option<Webhook>, WebhookRepositoryError>;

    async fn list_for_user(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<Vec<Webhook>, WebhookRepositoryError>;

    async fn delete(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        id: WebhookId,
    ) -> Result<bool, WebhookRepositoryError>;

    async fn touch_last_used(
        &self,
        tenant_id: TenantId,
        id: WebhookId,
        at: DateTime<Utc>,
    ) -> Result<(), WebhookRepositoryError>;
}
