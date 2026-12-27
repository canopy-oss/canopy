use std::sync::Arc;

use async_trait::async_trait;
use canopy_protocol::{
    ApiScope, PluginInstanceId, TenantId, UserId, WebhookId,
    rpc::{PluginStatus, RpcRequest},
};
use canopy_server_repositories::{
    users::{User, UserDetails, UserRepository, UserRepositoryError, UserStatus},
    webhook::{Webhook, WebhookRepository, WebhookRepositoryError},
};
use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{
    authn::{
        AccountVerifier, AccountVerifierError, ActiveAccount, AuthenticatedPrincipal,
        oauth::PublicOrigin,
    },
    authz::{AuthorizationError, AuthorizationService},
    rpc::{DescribedPluginInstance, IdempotencyKey, PluginService, PluginServiceError},
    token::{SecretToken, TokenFactory},
};

#[cfg(test)]
mod tests;
mod webhook_name;

pub use webhook_name::{InvalidWebhookName, WebhookName};

/// Recognizable prefix for Canopy inbound webhook tokens.
pub const WEBHOOK_TOKEN_PREFIX: &str = "cwh_";

const LAST_USED_UPDATE_INTERVAL: chrono::Duration = chrono::Duration::minutes(1);

/// Plaintext inbound webhook secret whose backing memory is zeroized on drop.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct WebhookToken(SecretToken);

impl WebhookToken {
    pub fn new(value: impl Into<String>) -> Self {
        Self(SecretToken::new(value))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl AsRef<str> for WebhookToken {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl From<SecretToken> for WebhookToken {
    fn from(value: SecretToken) -> Self {
        Self(value)
    }
}

impl From<String> for WebhookToken {
    fn from(value: String) -> Self {
        Self(SecretToken::from(value))
    }
}

impl std::fmt::Debug for WebhookToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WebhookToken([redacted])")
    }
}

/// Input parameters for creating a service account inbound webhook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateWebhook {
    pub name: WebhookName,
    pub plugin_instance_id: PluginInstanceId,
    pub function: String,
    pub expires_at: Option<DateTime<Utc>>,
}

/// Non-secret metadata describing an inbound webhook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebhookSummary {
    pub id: WebhookId,
    pub plugin_instance_id: PluginInstanceId,
    pub function: String,
    pub name: String,
    pub token_prefix: String,
    pub expires_at: Option<DateTime<Utc>>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub created_by: Option<UserId>,
}

impl From<Webhook> for WebhookSummary {
    fn from(value: Webhook) -> Self {
        Self {
            id: value.id,
            plugin_instance_id: value.plugin_instance_id,
            function: value.function,
            name: value.name,
            token_prefix: value.token_prefix,
            expires_at: value.expires_at,
            last_used_at: value.last_used_at,
            created_at: value.created_at,
            created_by: value.created_by,
        }
    }
}

/// Newly created inbound webhook including its one-time plaintext token and URL.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct IssuedWebhook {
    #[zeroize(skip)]
    pub summary: WebhookSummary,
    pub token: WebhookToken,
    pub url: String,
}

impl std::fmt::Debug for IssuedWebhook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IssuedWebhook")
            .field("summary", &self.summary)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum WebhookServiceError {
    #[error("tenant management role required")]
    Forbidden,
    #[error("credential lacks required scope: {0}")]
    InsufficientScope(ApiScope),
    #[error("service account was not found")]
    NotFound,
    #[error("service account is inactive")]
    InactiveServiceAccount,
    #[error("plugin instance was not found")]
    PluginInstanceNotFound,
    #[error("plugin does not contain server module")]
    MissingServerModule,
    #[error("plugin function was not found")]
    FunctionNotFound,
    #[error("webhook expiration must be in the future")]
    InvalidExpiration,
    #[error("webhook was not found")]
    WebhookNotFound,
    #[error("RPC payload exceeds maximum allowed size")]
    PayloadTooLarge,
    #[error("a request with this idempotency key is already in progress")]
    IdempotencyConflict,
    #[error("idempotency key was already used with a different request payload")]
    IdempotencyKeyMismatch,
    #[error(transparent)]
    PluginError(#[from] PluginStatus),
    #[error("plugin execution timed out")]
    Timeout,
    #[error("plugin fault: {0}")]
    PluginFault(#[source] anyhow::Error),
    #[error("internal webhook error: {0}")]
    Internal(#[source] anyhow::Error),
}

impl From<AuthorizationError> for WebhookServiceError {
    fn from(error: AuthorizationError) -> Self {
        match error {
            AuthorizationError::Forbidden => Self::Forbidden,
            AuthorizationError::InsufficientScope(scope) => Self::InsufficientScope(scope),
            AuthorizationError::Internal(error) => Self::Internal(error),
        }
    }
}

impl From<UserRepositoryError> for WebhookServiceError {
    fn from(error: UserRepositoryError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<WebhookRepositoryError> for WebhookServiceError {
    fn from(error: WebhookRepositoryError) -> Self {
        match error {
            WebhookRepositoryError::NotFound => Self::NotFound,
            other => Self::Internal(other.into()),
        }
    }
}

impl From<AccountVerifierError> for WebhookServiceError {
    fn from(error: AccountVerifierError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<PluginServiceError> for WebhookServiceError {
    fn from(error: PluginServiceError) -> Self {
        match error {
            PluginServiceError::PluginInstanceNotFound => Self::PluginInstanceNotFound,
            PluginServiceError::InvalidRequest(message) => {
                Self::Internal(anyhow::anyhow!("{message}"))
            }
            PluginServiceError::MissingServerModule => Self::MissingServerModule,
            PluginServiceError::PayloadTooLarge => Self::PayloadTooLarge,
            PluginServiceError::IdempotencyConflict => Self::IdempotencyConflict,
            PluginServiceError::IdempotencyKeyMismatch => Self::IdempotencyKeyMismatch,
            PluginServiceError::PluginError(status) => Self::PluginError(status),
            PluginServiceError::Timeout => Self::Timeout,
            PluginServiceError::PluginFault(error) => Self::PluginFault(error),
            PluginServiceError::InternalEngineError(error) => Self::Internal(error),
        }
    }
}

/// Outbound port for authorizing tenant management operations on webhooks.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait WebhookAuthorizer: Send + Sync {
    async fn authorize_tenant_manager(
        &self,
        principal: &AuthenticatedPrincipal,
        scope: ApiScope,
    ) -> Result<(), AuthorizationError>;
}

#[async_trait]
impl WebhookAuthorizer for AuthorizationService {
    async fn authorize_tenant_manager(
        &self,
        principal: &AuthenticatedPrincipal,
        scope: ApiScope,
    ) -> Result<(), AuthorizationError> {
        AuthorizationService::authorize_tenant_manager(self, principal, scope).await
    }
}

/// Outbound port for verifying that a webhook's tenant and owning user are active.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait WebhookAccountVerifier: Send + Sync {
    async fn verify(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<Option<ActiveAccount>, AccountVerifierError>;
}

#[async_trait]
impl WebhookAccountVerifier for AccountVerifier {
    async fn verify(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<Option<ActiveAccount>, AccountVerifierError> {
        AccountVerifier::verify(self, tenant_id, user_id).await
    }
}

/// Outbound port for inspecting and invoking plugin RPC methods for a webhook.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait WebhookPluginInvoker: Send + Sync {
    async fn describe_instance(
        &self,
        principal: &AuthenticatedPrincipal,
        instance_id: PluginInstanceId,
    ) -> Result<DescribedPluginInstance, PluginServiceError>;

    async fn execute_rpc(
        &self,
        principal: &AuthenticatedPrincipal,
        instance_id: PluginInstanceId,
        request: RpcRequest,
        idempotency_key: IdempotencyKey,
    ) -> Result<Value, PluginServiceError>;
}

#[async_trait]
impl WebhookPluginInvoker for PluginService {
    async fn describe_instance(
        &self,
        principal: &AuthenticatedPrincipal,
        instance_id: PluginInstanceId,
    ) -> Result<DescribedPluginInstance, PluginServiceError> {
        PluginService::describe_instance(self, principal, instance_id).await
    }

    async fn execute_rpc(
        &self,
        principal: &AuthenticatedPrincipal,
        instance_id: PluginInstanceId,
        request: RpcRequest,
        idempotency_key: IdempotencyKey,
    ) -> Result<Value, PluginServiceError> {
        PluginService::execute_rpc(self, principal, instance_id, request, idempotency_key).await
    }
}

/// Manages service-account inbound webhooks and executes webhook-triggered plugin RPCs.
pub struct WebhookService {
    webhooks: Arc<dyn WebhookRepository>,
    users: Arc<dyn UserRepository>,
    authorization: Arc<dyn WebhookAuthorizer>,
    plugins: Arc<dyn WebhookPluginInvoker>,
    accounts: Arc<dyn WebhookAccountVerifier>,
    tokens: Arc<dyn TokenFactory>,
    public_origin: Option<PublicOrigin>,
}

impl WebhookService {
    pub fn new(
        webhooks: Arc<dyn WebhookRepository>,
        users: Arc<dyn UserRepository>,
        authorization: Arc<dyn WebhookAuthorizer>,
        plugins: Arc<dyn WebhookPluginInvoker>,
        accounts: Arc<dyn WebhookAccountVerifier>,
        tokens: Arc<dyn TokenFactory>,
        public_origin: Option<PublicOrigin>,
    ) -> Self {
        Self {
            webhooks,
            users,
            authorization,
            plugins,
            accounts,
            tokens,
            public_origin,
        }
    }

    /// Creates an inbound webhook bound to a service account, plugin instance, and RPC function.
    #[tracing::instrument(
        skip_all,
        fields(
            tenant_id = %principal.tenant_id,
            user_id = %principal.user_id,
            %service_account_id,
            instance_id = %request.plugin_instance_id,
            function = %request.function,
        )
    )]
    pub async fn create_service_account_webhook(
        &self,
        principal: &AuthenticatedPrincipal,
        service_account_id: UserId,
        request: CreateWebhook,
    ) -> Result<IssuedWebhook, WebhookServiceError> {
        self.authorization
            .authorize_tenant_manager(principal, ApiScope::AdminWrite)
            .await?;

        let service_account = self
            .load_service_account(principal.tenant_id, service_account_id)
            .await?;

        if service_account.status != UserStatus::Active {
            return Err(WebhookServiceError::InactiveServiceAccount);
        }

        let now = Utc::now();

        if request.expires_at.is_some_and(|expires| expires <= now) {
            return Err(WebhookServiceError::InvalidExpiration);
        }

        let acting_principal = AuthenticatedPrincipal::webhook(
            principal.tenant_id,
            service_account.id,
            WebhookId::from(Uuid::nil()),
        );

        let described = self
            .plugins
            .describe_instance(&acting_principal, request.plugin_instance_id)
            .await?;

        if !described
            .manifest
            .methods
            .iter()
            .any(|method| method.name == request.function)
        {
            return Err(WebhookServiceError::FunctionNotFound);
        }

        let (secret_token, public_token) = self.tokens.generate(WEBHOOK_TOKEN_PREFIX);
        let token = WebhookToken::from(secret_token);

        let webhook = Webhook {
            id: WebhookId::from(Uuid::now_v7()),
            tenant_id: principal.tenant_id,
            user_id: service_account.id,
            plugin_instance_id: request.plugin_instance_id,
            function: request.function,
            name: request.name.into(),
            token_prefix: public_token.prefix,
            token_hash: public_token.hash,
            expires_at: request.expires_at,
            last_used_at: None,
            created_at: now,
            created_by: Some(principal.user_id),
        };

        let saved = self.webhooks.create(webhook).await?;

        tracing::info!(
            tenant_id = %principal.tenant_id,
            webhook_id = %saved.id,
            %service_account_id,
            instance_id = %saved.plugin_instance_id,
            function = %saved.function,
            "created service account webhook"
        );

        let path = format!("/webhooks/{}", token.as_str());

        let url = match &self.public_origin {
            Some(origin) => origin.join_path(&path),
            None => path,
        };

        Ok(IssuedWebhook {
            summary: saved.into(),
            token,
            url,
        })
    }

    /// Lists inbound webhooks owned by a service account.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, %service_account_id)
    )]
    pub async fn list_service_account_webhooks(
        &self,
        principal: &AuthenticatedPrincipal,
        service_account_id: UserId,
    ) -> Result<Vec<WebhookSummary>, WebhookServiceError> {
        self.authorization
            .authorize_tenant_manager(principal, ApiScope::AdminRead)
            .await?;

        self.load_service_account(principal.tenant_id, service_account_id)
            .await?;

        let webhooks = self
            .webhooks
            .list_for_user(principal.tenant_id, service_account_id)
            .await?;

        Ok(webhooks.into_iter().map(Into::into).collect())
    }

    /// Permanently deletes an inbound webhook owned by a service account.
    #[tracing::instrument(
        skip_all,
        fields(
            tenant_id = %principal.tenant_id,
            user_id = %principal.user_id,
            %service_account_id,
            %webhook_id,
        )
    )]
    pub async fn delete_service_account_webhook(
        &self,
        principal: &AuthenticatedPrincipal,
        service_account_id: UserId,
        webhook_id: WebhookId,
    ) -> Result<(), WebhookServiceError> {
        self.authorization
            .authorize_tenant_manager(principal, ApiScope::AdminWrite)
            .await?;

        self.load_service_account(principal.tenant_id, service_account_id)
            .await?;

        let deleted = self
            .webhooks
            .delete(principal.tenant_id, service_account_id, webhook_id)
            .await?;

        if !deleted {
            return Err(WebhookServiceError::WebhookNotFound);
        }

        tracing::info!(
            tenant_id = %principal.tenant_id,
            %webhook_id,
            %service_account_id,
            "deleted service account webhook"
        );

        Ok(())
    }

    /// Invokes the plugin RPC bound to `token` with `payload`.
    #[tracing::instrument(
        skip_all,
        fields(
            tenant_id = tracing::field::Empty,
            webhook_id = tracing::field::Empty,
            instance_id = tracing::field::Empty,
            function = tracing::field::Empty,
        )
    )]
    pub async fn invoke(
        &self,
        token: &WebhookToken,
        payload: Value,
        idempotency_key: IdempotencyKey,
    ) -> Result<Value, WebhookServiceError> {
        let raw_token = token.as_str();

        if !self.tokens.matches(WEBHOOK_TOKEN_PREFIX, raw_token) {
            return Err(WebhookServiceError::WebhookNotFound);
        }

        let hash = self.tokens.hash(raw_token);

        let webhook = self
            .webhooks
            .find_by_hash(&hash)
            .await?
            .ok_or(WebhookServiceError::WebhookNotFound)?;

        let span = tracing::Span::current();

        span.record("tenant_id", tracing::field::display(webhook.tenant_id));
        span.record("webhook_id", tracing::field::display(webhook.id));
        span.record(
            "instance_id",
            tracing::field::display(webhook.plugin_instance_id),
        );
        span.record("function", webhook.function.as_str());

        let now = Utc::now();

        if webhook.expires_at.is_some_and(|expires| expires <= now) {
            return Err(WebhookServiceError::WebhookNotFound);
        }

        let account = self
            .accounts
            .verify(webhook.tenant_id, webhook.user_id)
            .await?
            .ok_or(WebhookServiceError::WebhookNotFound)?;

        if !matches!(account.user.details, UserDetails::ServiceAccount(_)) {
            return Err(WebhookServiceError::WebhookNotFound);
        }

        let principal =
            AuthenticatedPrincipal::webhook(webhook.tenant_id, webhook.user_id, webhook.id);

        let request = RpcRequest {
            function: webhook.function,
            data: payload,
        };

        let result = self
            .plugins
            .execute_rpc(
                &principal,
                webhook.plugin_instance_id,
                request,
                idempotency_key,
            )
            .await;

        if matches!(result, Err(PluginServiceError::PluginInstanceNotFound)) {
            return Err(WebhookServiceError::WebhookNotFound);
        }

        let should_touch_last_used = webhook
            .last_used_at
            .is_none_or(|last_used| now - last_used >= LAST_USED_UPDATE_INTERVAL);

        if should_touch_last_used
            && let Err(error) = self
                .webhooks
                .touch_last_used(webhook.tenant_id, webhook.id, now)
                .await
        {
            tracing::warn!(%error, webhook_id = %webhook.id, "failed to update webhook last_used_at");
        }

        result.map_err(Into::into)
    }

    async fn load_service_account(
        &self,
        tenant_id: TenantId,
        service_account_id: UserId,
    ) -> Result<User, WebhookServiceError> {
        self.users
            .get(tenant_id, service_account_id)
            .await?
            .filter(|user| matches!(user.details, UserDetails::ServiceAccount(_)))
            .ok_or(WebhookServiceError::NotFound)
    }
}
