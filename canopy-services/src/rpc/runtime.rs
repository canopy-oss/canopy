//! Transaction-backed [`CanopyPluginRuntime`] enforcing parent/child authorization policy.

use std::sync::Arc;

use async_trait::async_trait;
use canopy_protocol::{
    AcpSessionId, ChildPage, ChildQuery, CompositeKey, JsonObject, NewAgentSession,
    NewPluginInstance, ObjectPage, TenantId,
};
use canopy_server_repositories::{
    acp_session::{NewAcpSession, NewAcpSessionSubscription},
    plugin::{
        AccessScope, Object, PluginInstance, PluginInstanceId, PluginPolicy, PluginRepositoryError,
        PluginRepositoryTransaction, Put, Query,
    },
    users::{UserDetails, UserRepository, UserStatus},
};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::authz::AuthorizationService;

use super::{CanopyPluginRuntime, PluginRuntimeError};

/// Initial ACP prompt buffered during a plugin transaction until commit succeeds.
pub(super) struct PendingAgentSession {
    pub(super) session_id: AcpSessionId,
    pub(super) prompt: String,
    pub(super) context: Option<serde_json::Value>,
}

/// Scoped host runtime backed by an active [`PluginRepositoryTransaction`].
pub(super) struct TransactionalPluginRuntime {
    tenant_id: TenantId,
    instance_id: PluginInstanceId,
    users: Arc<dyn UserRepository>,
    authorization: Arc<AuthorizationService>,
    transaction: Mutex<Box<dyn PluginRepositoryTransaction>>,
    pending_sessions: Mutex<Vec<PendingAgentSession>>,
}

impl TransactionalPluginRuntime {
    pub(super) fn new(
        tenant_id: TenantId,
        instance_id: PluginInstanceId,
        users: Arc<dyn UserRepository>,
        authorization: Arc<AuthorizationService>,
        transaction: Box<dyn PluginRepositoryTransaction>,
    ) -> Self {
        Self {
            tenant_id,
            instance_id,
            users,
            authorization,
            transaction: Mutex::new(transaction),
            pending_sessions: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn into_parts(
        self,
    ) -> (
        Box<dyn PluginRepositoryTransaction>,
        Vec<PendingAgentSession>,
    ) {
        (
            self.transaction.into_inner(),
            self.pending_sessions.into_inner(),
        )
    }
}

async fn direct_child(
    transaction: &mut Box<dyn PluginRepositoryTransaction>,
    caller: PluginInstanceId,
    id: PluginInstanceId,
) -> Result<Option<PluginInstance>, PluginRuntimeError> {
    let Some(instance) = transaction.get_instance(id).await? else {
        return Ok(None);
    };

    if instance.parent != Some(caller) {
        return Ok(None);
    }

    let path = transaction.access(id, AccessScope::Ancestors).await?;

    Ok(
        AuthorizationService::evaluate_access(&path, AccessScope::Ancestors)
            .is_ok()
            .then_some(instance),
    )
}

fn not_found() -> PluginRuntimeError {
    PluginRepositoryError::NotFound.into()
}

#[async_trait]
impl CanopyPluginRuntime for TransactionalPluginRuntime {
    async fn put_object(&self, object: Put) -> Result<Object, PluginRuntimeError> {
        Ok(self
            .transaction
            .lock()
            .await
            .put_object(self.instance_id, object)
            .await?)
    }

    async fn get_object(&self, key: CompositeKey) -> Result<Option<Object>, PluginRuntimeError> {
        Ok(self
            .transaction
            .lock()
            .await
            .get_object(self.instance_id, key)
            .await?)
    }

    async fn query_objects(&self, query: Query) -> Result<ObjectPage, PluginRuntimeError> {
        Ok(self
            .transaction
            .lock()
            .await
            .query_objects(self.instance_id, query)
            .await?)
    }

    async fn delete_object(&self, key: CompositeKey) -> Result<Option<Object>, PluginRuntimeError> {
        Ok(self
            .transaction
            .lock()
            .await
            .delete_object(self.instance_id, key)
            .await?)
    }

    async fn create_instance(
        &self,
        mut instance: NewPluginInstance,
    ) -> Result<PluginInstance, PluginRuntimeError> {
        instance.parent = Some(self.instance_id);

        Ok(self
            .transaction
            .lock()
            .await
            .create_instance(instance)
            .await?)
    }

    async fn list_children(&self, query: ChildQuery) -> Result<ChildPage, PluginRuntimeError> {
        Ok(self
            .transaction
            .lock()
            .await
            .list_children(self.instance_id, query)
            .await?)
    }

    async fn get_child_instance(
        &self,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRuntimeError> {
        let mut transaction = self.transaction.lock().await;

        direct_child(&mut transaction, self.instance_id, id).await
    }

    async fn delete_child_instance(
        &self,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRuntimeError> {
        let mut transaction = self.transaction.lock().await;

        if direct_child(&mut transaction, self.instance_id, id)
            .await?
            .is_none()
        {
            return Err(not_found());
        }

        let subtree = transaction.access(id, AccessScope::Subtree).await?;

        if AuthorizationService::evaluate_access(&subtree, AccessScope::Subtree).is_err() {
            return Err(not_found());
        }

        Ok(transaction.delete_instance(id).await?)
    }

    async fn update_metadata(
        &self,
        patch: JsonObject,
    ) -> Result<PluginInstance, PluginRuntimeError> {
        Ok(self
            .transaction
            .lock()
            .await
            .update_metadata(self.instance_id, patch)
            .await?)
    }

    async fn update_child_config(
        &self,
        id: PluginInstanceId,
        patch: JsonObject,
    ) -> Result<PluginInstance, PluginRuntimeError> {
        let mut transaction = self.transaction.lock().await;

        if direct_child(&mut transaction, self.instance_id, id)
            .await?
            .is_none()
        {
            return Err(not_found());
        }

        Ok(transaction.update_config(id, patch).await?)
    }

    async fn update_child_access_policy(
        &self,
        id: PluginInstanceId,
        policy: PluginPolicy,
    ) -> Result<PluginInstance, PluginRuntimeError> {
        let mut transaction = self.transaction.lock().await;

        if direct_child(&mut transaction, self.instance_id, id)
            .await?
            .is_none()
        {
            return Err(not_found());
        }

        Ok(transaction.update_access_policy(id, policy).await?)
    }

    async fn create_agent_session(
        &self,
        session: NewAgentSession,
    ) -> Result<AcpSessionId, PluginRuntimeError> {
        let agent = self
            .users
            .get(self.tenant_id, session.agent_id)
            .await?
            .filter(|user| {
                user.status == UserStatus::Active && matches!(user.details, UserDetails::Agent(_))
            })
            .ok_or_else(|| {
                PluginRuntimeError::InvalidArgument(
                    "agent is not authorized for this plugin instance".into(),
                )
            })?;

        self.authorization
            .authorize_user_plugin_instance(self.tenant_id, agent.id, self.instance_id)
            .await?;

        let session_id = AcpSessionId::from(Uuid::new_v4());

        let subscriptions = session
            .subscriptions
            .into_iter()
            .map(|sub| NewAcpSessionSubscription {
                session_id,
                plugin_instance_id: self.instance_id,
                event_name: sub.event_name,
                filter: sub.filter,
            })
            .collect();

        self.transaction
            .lock()
            .await
            .create_acp_session(
                NewAcpSession {
                    id: session_id,
                    agent_user_id: session.agent_id,
                },
                subscriptions,
            )
            .await?;

        self.pending_sessions
            .lock()
            .await
            .push(PendingAgentSession {
                session_id,
                prompt: session.prompt,
                context: session.context,
            });

        Ok(session_id)
    }
}

#[cfg(test)]
mod tests {
    use canopy_plugin_cache::{PluginIdentity, PluginName, PluginVersion};
    use canopy_server_repositories::plugin::{
        AccessMode, InstanceAccess, MockPluginRepositoryTransaction,
    };
    use chrono::Utc;
    use uuid::Uuid;

    use super::*;

    fn sample_instance(id: PluginInstanceId, parent: Option<PluginInstanceId>) -> PluginInstance {
        let now = Utc::now();

        PluginInstance {
            id,
            identity: PluginIdentity::new(
                PluginName::new("example/plugin").unwrap(),
                PluginVersion::new("1.0.0").unwrap(),
            ),
            parent,
            config: JsonObject::new(),
            metadata: JsonObject::new(),
            created_at: now,
            updated_at: now,
            created_by: Uuid::from_u128(5).into(),
            updated_by: Uuid::from_u128(5).into(),
        }
    }

    #[tokio::test]
    async fn direct_child_and_not_found_enforce_parent_scope() {
        let caller: PluginInstanceId = Uuid::from_u128(10).into();
        let child: PluginInstanceId = Uuid::from_u128(11).into();
        let stranger: PluginInstanceId = Uuid::from_u128(12).into();

        let child_instance = sample_instance(child, Some(caller));
        let stranger_instance = sample_instance(stranger, Some(Uuid::from_u128(99).into()));

        let mut tx = MockPluginRepositoryTransaction::new();

        tx.expect_access().returning(|id, _| {
            Ok(vec![InstanceAccess {
                id,
                mode: AccessMode::Public,
                member: false,
            }])
        });

        tx.expect_get_instance().returning(move |id| {
            if id == child {
                Ok(Some(child_instance.clone()))
            } else if id == stranger {
                Ok(Some(stranger_instance.clone()))
            } else {
                Ok(None)
            }
        });

        let users = Arc::new(canopy_server_repositories::users::MockUserRepository::new());

        let authorization = Arc::new(AuthorizationService::new(
            users.clone(),
            Arc::new(canopy_server_repositories::tenant::MockTenantRepository::new()),
            Arc::new(canopy_server_repositories::plugin::MockPluginRepository::new()),
        ));

        let runtime = TransactionalPluginRuntime::new(
            TenantId::from(Uuid::from_u128(1)),
            caller,
            users,
            authorization,
            Box::new(tx),
        );

        let direct = runtime.get_child_instance(child).await.unwrap();

        assert_eq!(direct.map(|instance| instance.id), Some(child));

        assert!(
            runtime
                .get_child_instance(stranger)
                .await
                .unwrap()
                .is_none()
        );

        assert!(matches!(
            not_found(),
            PluginRuntimeError::InvalidArgument(_)
        ));
    }
}
