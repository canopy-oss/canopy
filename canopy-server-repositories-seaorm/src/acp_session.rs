use async_trait::async_trait;
use canopy_server_repositories::{
    acp_session::{
        AcpSession, AcpSessionId, AcpSessionRepository, AcpSessionRepositoryError as Error,
        AcpSessionState, AcpSessionSubscription, AcpSessionSubscriptionFilter, AcpSubscriptionId,
        MatchedAcpSessionSubscription, NewAcpSession, NewAcpSessionSubscription,
    },
    plugin::PluginInstanceId,
    tenant::TenantId,
    users::UserId,
};
use sea_orm::{DatabaseConnection, TransactionTrait};

use crate::error::acp_session_error;

pub(crate) mod queries;

#[derive(Clone)]
pub struct SeaOrmAcpSessionRepository {
    db: DatabaseConnection,
}

impl SeaOrmAcpSessionRepository {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

#[async_trait]
impl AcpSessionRepository for SeaOrmAcpSessionRepository {
    async fn create(
        &self,
        tenant_id: TenantId,
        session: NewAcpSession,
        subscriptions: Vec<NewAcpSessionSubscription>,
    ) -> Result<AcpSession, Error> {
        let tx = self.db.begin().await.map_err(acp_session_error)?;

        let created = queries::create(&tx, tenant_id, session, subscriptions).await?;

        tx.commit().await.map_err(acp_session_error)?;

        Ok(created)
    }

    async fn update_state(
        &self,
        tenant_id: TenantId,
        id: AcpSessionId,
        state: AcpSessionState,
    ) -> Result<AcpSession, Error> {
        queries::update_state(&self.db, tenant_id, id, state).await
    }

    async fn get(
        &self,
        tenant_id: TenantId,
        id: AcpSessionId,
    ) -> Result<Option<AcpSession>, Error> {
        queries::get(&self.db, tenant_id, id).await
    }

    async fn list(
        &self,
        tenant_id: TenantId,
        agent_user_id: Option<UserId>,
    ) -> Result<Vec<AcpSession>, Error> {
        queries::list(&self.db, tenant_id, agent_user_id).await
    }

    async fn create_subscription(
        &self,
        tenant_id: TenantId,
        sub: NewAcpSessionSubscription,
    ) -> Result<AcpSessionSubscription, Error> {
        queries::create_subscription(&self.db, tenant_id, sub).await
    }

    async fn list_subscriptions(
        &self,
        tenant_id: TenantId,
        filter: AcpSessionSubscriptionFilter,
    ) -> Result<Vec<AcpSessionSubscription>, Error> {
        queries::list_subscriptions(&self.db, tenant_id, filter).await
    }

    async fn find_matching_subscriptions(
        &self,
        tenant_id: TenantId,
        plugin_instance_id: PluginInstanceId,
        event_name: &str,
    ) -> Result<Vec<MatchedAcpSessionSubscription>, Error> {
        queries::find_matching_subscriptions(&self.db, tenant_id, plugin_instance_id, event_name)
            .await
    }

    async fn delete_subscriptions(
        &self,
        tenant_id: TenantId,
        session_id: AcpSessionId,
        subscription_id: Option<AcpSubscriptionId>,
    ) -> Result<u64, Error> {
        queries::delete_subscriptions(&self.db, tenant_id, session_id, subscription_id).await
    }
}
