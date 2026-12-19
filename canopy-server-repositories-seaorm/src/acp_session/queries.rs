use canopy_server_repositories::{
    acp_session::{
        AcpSession, AcpSessionId, AcpSessionRepositoryError as Error, AcpSessionState,
        AcpSessionSubscription, AcpSessionSubscriptionFilter, AcpSubscriptionId,
        MatchedAcpSessionSubscription, NewAcpSession, NewAcpSessionSubscription,
    },
    plugin::{JsonObject, PluginInstanceId},
    tenant::TenantId,
    users::UserId,
};
use chrono::Utc;
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseTransaction, EntityTrait, QueryFilter,
    QueryOrder, Set,
};
use uuid::Uuid;

use crate::{
    entities::{
        acp_session::{ActiveModel, Column, Entity, Model, Status},
        acp_session_subscription as subscription,
    },
    error::acp_session_error,
};

impl TryFrom<Model> for AcpSession {
    type Error = anyhow::Error;

    fn try_from(model: Model) -> anyhow::Result<Self> {
        let state = match model.status {
            Status::Creating => AcpSessionState::Creating,
            Status::Ready => {
                let remote_session_id = model.remote_session_id.ok_or_else(|| {
                    anyhow::anyhow!("ready acp session missing remote_session_id")
                })?;

                AcpSessionState::Ready { remote_session_id }
            }
            Status::Failed => AcpSessionState::Failed,
        };

        Ok(Self {
            tenant_id: model.tenant_id.into(),
            id: model.id.into(),
            agent_user_id: model.agent_user_id.into(),
            state,
            created_at: model.created_at,
        })
    }
}

impl TryFrom<subscription::Model> for AcpSessionSubscription {
    type Error = anyhow::Error;

    fn try_from(model: subscription::Model) -> anyhow::Result<Self> {
        let filter = model
            .filter
            .map(serde_json::from_value::<JsonObject>)
            .transpose()?;

        Ok(Self {
            tenant_id: model.tenant_id.into(),
            id: model.id.into(),
            session_id: model.session_id.into(),
            plugin_instance_id: model.plugin_instance_id.into(),
            event_name: model.event_name,
            filter,
            created_at: model.created_at,
        })
    }
}

pub(crate) async fn create(
    tx: &DatabaseTransaction,
    tenant_id: TenantId,
    session: NewAcpSession,
    subscriptions: Vec<NewAcpSessionSubscription>,
) -> Result<AcpSession, Error> {
    let now = Utc::now();

    let model = Model {
        tenant_id: tenant_id.into(),
        id: session.id.into(),
        agent_user_id: session.agent_user_id.into(),
        status: Status::Creating,
        remote_session_id: None,
        created_at: now,
    };

    Entity::insert(ActiveModel::from(model))
        .exec_without_returning(tx)
        .await
        .map_err(acp_session_error)?;

    if !subscriptions.is_empty() {
        let mut models = Vec::with_capacity(subscriptions.len());

        for sub in subscriptions {
            let filter = sub
                .filter
                .map(serde_json::to_value)
                .transpose()
                .map_err(|error| Error::Storage(error.into()))?;

            models.push(subscription::ActiveModel::from(subscription::Model {
                tenant_id: tenant_id.into(),
                id: Uuid::new_v4(),
                session_id: sub.session_id.into(),
                plugin_instance_id: sub.plugin_instance_id.into(),
                event_name: sub.event_name,
                filter,
                created_at: now,
            }));
        }

        subscription::Entity::insert_many(models)
            .exec_without_returning(tx)
            .await
            .map_err(acp_session_error)?;
    }

    Ok(AcpSession {
        tenant_id,
        id: session.id,
        agent_user_id: session.agent_user_id,
        state: AcpSessionState::Creating,
        created_at: now,
    })
}

pub(crate) async fn update_state(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: AcpSessionId,
    state: AcpSessionState,
) -> Result<AcpSession, Error> {
    let (status, remote_session_id) = match state {
        AcpSessionState::Creating => (Status::Creating, None),
        AcpSessionState::Ready { remote_session_id } => (Status::Ready, Some(remote_session_id)),
        AcpSessionState::Failed => (Status::Failed, None),
    };

    let row = Entity::update_many()
        .set(ActiveModel {
            status: Set(status),
            remote_session_id: Set(remote_session_id),
            ..Default::default()
        })
        .filter(Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(Column::Id.eq(Uuid::from(id)))
        .exec_with_returning(db)
        .await
        .map_err(acp_session_error)?
        .pop()
        .ok_or(Error::NotFound)?;

    row.try_into().map_err(Error::Storage)
}

pub(crate) async fn get(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: AcpSessionId,
) -> Result<Option<AcpSession>, Error> {
    let row = Entity::find_by_id((tenant_id.into(), id.into()))
        .one(db)
        .await
        .map_err(acp_session_error)?;

    row.map(TryInto::try_into)
        .transpose()
        .map_err(Error::Storage)
}

pub(crate) async fn list(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    agent_user_id: Option<UserId>,
) -> Result<Vec<AcpSession>, Error> {
    let mut query = Entity::find().filter(Column::TenantId.eq(Uuid::from(tenant_id)));

    if let Some(agent_user_id) = agent_user_id {
        query = query.filter(Column::AgentUserId.eq(Uuid::from(agent_user_id)));
    }

    let rows = query
        .order_by_desc(Column::CreatedAt)
        .all(db)
        .await
        .map_err(acp_session_error)?;

    rows.into_iter()
        .map(TryInto::try_into)
        .collect::<anyhow::Result<Vec<_>>>()
        .map_err(Error::Storage)
}

pub(crate) async fn create_subscription(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    sub: NewAcpSessionSubscription,
) -> Result<AcpSessionSubscription, Error> {
    let now = Utc::now();
    let id = Uuid::new_v4();

    let filter = sub
        .filter
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(|error| Error::Storage(error.into()))?;

    let model = subscription::Model {
        tenant_id: tenant_id.into(),
        id,
        session_id: sub.session_id.into(),
        plugin_instance_id: sub.plugin_instance_id.into(),
        event_name: sub.event_name.clone(),
        filter,
        created_at: now,
    };

    subscription::Entity::insert(subscription::ActiveModel::from(model))
        .exec_without_returning(db)
        .await
        .map_err(acp_session_error)?;

    Ok(AcpSessionSubscription {
        tenant_id,
        id: id.into(),
        session_id: sub.session_id,
        plugin_instance_id: sub.plugin_instance_id,
        event_name: sub.event_name,
        filter: sub.filter,
        created_at: now,
    })
}

pub(crate) async fn list_subscriptions(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    filter: AcpSessionSubscriptionFilter,
) -> Result<Vec<AcpSessionSubscription>, Error> {
    let mut query = subscription::Entity::find()
        .filter(subscription::Column::TenantId.eq(Uuid::from(tenant_id)));

    if let Some(session_id) = filter.session_id {
        query = query.filter(subscription::Column::SessionId.eq(Uuid::from(session_id)));
    }

    if let Some(plugin_instance_id) = filter.plugin_instance_id {
        query =
            query.filter(subscription::Column::PluginInstanceId.eq(Uuid::from(plugin_instance_id)));
    }

    if let Some(event_name) = filter.event_name {
        query = query.filter(
            Condition::any()
                .add(subscription::Column::EventName.is_null())
                .add(subscription::Column::EventName.eq(event_name)),
        );
    }

    let rows = query
        .order_by_asc(subscription::Column::CreatedAt)
        .all(db)
        .await
        .map_err(acp_session_error)?;

    rows.into_iter()
        .map(TryInto::try_into)
        .collect::<anyhow::Result<Vec<_>>>()
        .map_err(Error::Storage)
}

pub(crate) async fn find_matching_subscriptions(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    plugin_instance_id: PluginInstanceId,
    event_name: &str,
) -> Result<Vec<MatchedAcpSessionSubscription>, Error> {
    let rows = subscription::Entity::find()
        .filter(subscription::Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(subscription::Column::PluginInstanceId.eq(Uuid::from(plugin_instance_id)))
        .filter(
            Condition::any()
                .add(subscription::Column::EventName.is_null())
                .add(subscription::Column::EventName.eq(event_name)),
        )
        .find_also_related(Entity)
        .order_by_asc(subscription::Column::CreatedAt)
        .all(db)
        .await
        .map_err(acp_session_error)?;

    let mut matched = Vec::with_capacity(rows.len());

    for (sub_model, session_model) in rows {
        let Some(session_model) = session_model else {
            continue;
        };

        let session = AcpSession::try_from(session_model).map_err(Error::Storage)?;
        let subscription = AcpSessionSubscription::try_from(sub_model).map_err(Error::Storage)?;

        matched.push(MatchedAcpSessionSubscription {
            session,
            subscription,
        });
    }

    Ok(matched)
}

pub(crate) async fn delete_subscriptions(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    session_id: AcpSessionId,
    subscription_id: Option<AcpSubscriptionId>,
) -> Result<u64, Error> {
    let mut query = subscription::Entity::delete_many()
        .filter(subscription::Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(subscription::Column::SessionId.eq(Uuid::from(session_id)));

    if let Some(subscription_id) = subscription_id {
        query = query.filter(subscription::Column::Id.eq(Uuid::from(subscription_id)));
    }

    let result = query.exec(db).await.map_err(acp_session_error)?;

    Ok(result.rows_affected)
}
