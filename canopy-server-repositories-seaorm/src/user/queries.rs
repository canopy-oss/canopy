use canopy_server_repositories::{
    tenant::TenantId,
    users::{
        AgentDetails, AgentTransportConfig, HumanDetails, NewUser, OIDCInfo, ServiceAccountDetails,
        User, UserDetails, UserDetailsPatch, UserId, UserIdentity, UserKind, UserPatch,
        UserRepositoryError as Error, UserRole, UserStatus,
    },
};
use chrono::Utc;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder, Set,
    UpdateMany,
    sea_query::{Expr, ExprTrait},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{
        user::{ActiveModel, Column, Entity, Kind, Model, Role, Status},
        user_identity as identity,
    },
    error::user_error,
};

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum AgentTransportRecord {
    AcpHttp {
        endpoint_url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bearer_token: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        headers: Vec<(String, String)>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mcp_token_ttl_seconds: Option<u64>,
    },
    AcpStdio {
        command: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        env: Vec<(String, String)>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mcp_token_ttl_seconds: Option<u64>,
    },
}

impl From<AgentTransportConfig> for AgentTransportRecord {
    fn from(value: AgentTransportConfig) -> Self {
        match value {
            AgentTransportConfig::AcpHttp {
                endpoint_url,
                bearer_token,
                headers,
                mcp_token_ttl_seconds,
            } => Self::AcpHttp {
                endpoint_url,
                bearer_token,
                headers,
                mcp_token_ttl_seconds,
            },
            AgentTransportConfig::AcpStdio {
                command,
                args,
                env,
                mcp_token_ttl_seconds,
            } => Self::AcpStdio {
                command,
                args,
                env,
                mcp_token_ttl_seconds,
            },
        }
    }
}

impl From<AgentTransportRecord> for AgentTransportConfig {
    fn from(value: AgentTransportRecord) -> Self {
        match value {
            AgentTransportRecord::AcpHttp {
                endpoint_url,
                bearer_token,
                headers,
                mcp_token_ttl_seconds,
            } => Self::AcpHttp {
                endpoint_url,
                bearer_token,
                headers,
                mcp_token_ttl_seconds,
            },
            AgentTransportRecord::AcpStdio {
                command,
                args,
                env,
                mcp_token_ttl_seconds,
            } => Self::AcpStdio {
                command,
                args,
                env,
                mcp_token_ttl_seconds,
            },
        }
    }
}

impl From<UserKind> for Kind {
    fn from(value: UserKind) -> Self {
        match value {
            UserKind::Human => Self::Human,
            UserKind::ServiceAccount => Self::ServiceAccount,
            UserKind::Agent => Self::Agent,
        }
    }
}

impl From<Kind> for UserKind {
    fn from(value: Kind) -> Self {
        match value {
            Kind::Human => Self::Human,
            Kind::ServiceAccount => Self::ServiceAccount,
            Kind::Agent => Self::Agent,
        }
    }
}

impl From<UserStatus> for Status {
    fn from(value: UserStatus) -> Self {
        match value {
            UserStatus::Active => Self::Active,
            UserStatus::Inactive => Self::Inactive,
        }
    }
}

impl From<UserRole> for Role {
    fn from(role: UserRole) -> Self {
        match role {
            UserRole::Member => Role::Member,
            UserRole::Admin => Role::Admin,
            UserRole::Owner => Role::Owner,
        }
    }
}

impl From<Role> for UserRole {
    fn from(role: Role) -> Self {
        match role {
            Role::Member => UserRole::Member,
            Role::Admin => UserRole::Admin,
            Role::Owner => UserRole::Owner,
        }
    }
}

impl TryFrom<Model> for User {
    type Error = anyhow::Error;

    fn try_from(model: Model) -> anyhow::Result<Self> {
        let details = match model.kind {
            Kind::Human => {
                let email = model
                    .email
                    .ok_or_else(|| anyhow::anyhow!("human user missing email"))?;

                UserDetails::Human(HumanDetails {
                    email,
                    email_verified: model.email_verified,
                    avatar_url: model.avatar_url,
                })
            }
            Kind::ServiceAccount => UserDetails::ServiceAccount(ServiceAccountDetails {
                description: model.description,
                created_by: model.created_by.map(Into::into),
            }),
            Kind::Agent => {
                let raw_transport = model
                    .agent_transport
                    .ok_or_else(|| anyhow::anyhow!("agent user missing transport config"))?;

                let transport_record: AgentTransportRecord = serde_json::from_value(raw_transport)?;

                UserDetails::Agent(AgentDetails {
                    description: model.description,
                    system_prompt: model.system_prompt,
                    transport: transport_record.into(),
                    created_by: model.created_by.map(Into::into),
                })
            }
        };

        Ok(Self {
            id: model.id.into(),
            display_name: model.display_name,
            role: model.role.into(),
            status: match model.status {
                Status::Active => UserStatus::Active,
                Status::Inactive => UserStatus::Inactive,
            },
            revision: model.revision.try_into()?,
            details,
            created_at: model.created_at,
        })
    }
}

impl From<identity::Model> for UserIdentity {
    fn from(model: identity::Model) -> Self {
        Self {
            id: model.id.into(),
            user: model.user_id.into(),
            oidc: OIDCInfo {
                issuer: model.issuer,
                subject: model.subject,
            },
            created_at: model.created_at,
        }
    }
}

pub(super) async fn create(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    user: NewUser,
) -> Result<User, Error> {
    let now = Utc::now();

    let mut model = ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(tenant_id.into()),
        status: Set(Status::Active),
        role: Set(user.role.into()),
        revision: Set(1),
        display_name: Set(user.display_name),
        email: Set(None),
        email_key: Set(None),
        email_verified: Set(false),
        avatar_url: Set(None),
        description: Set(None),
        system_prompt: Set(None),
        agent_transport: Set(None),
        created_by: Set(None),
        created_at: Set(now),
        profile_synced_at: Set(now),
        ..Default::default()
    };

    match user.details {
        UserDetails::Human(details) => {
            model.kind = Set(Kind::Human);
            model.email_key = Set(Some(details.email.to_lowercase()));
            model.email = Set(Some(details.email));
            model.email_verified = Set(details.email_verified);
            model.avatar_url = Set(details.avatar_url);
        }
        UserDetails::ServiceAccount(details) => {
            model.kind = Set(Kind::ServiceAccount);
            model.description = Set(details.description);
            model.created_by = Set(details.created_by.map(Into::into));
        }
        UserDetails::Agent(details) => {
            let transport_json =
                serde_json::to_value(AgentTransportRecord::from(details.transport))
                    .map_err(|error| Error::EngineError(error.into()))?;

            model.kind = Set(Kind::Agent);
            model.description = Set(details.description);
            model.system_prompt = Set(details.system_prompt);
            model.agent_transport = Set(Some(transport_json));
            model.created_by = Set(details.created_by.map(Into::into));
        }
    }

    let row = Entity::insert(model)
        .exec_with_returning(db)
        .await
        .map_err(user_error)?;

    row.try_into().map_err(Error::EngineError)
}

pub(super) async fn list(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    kind: Option<UserKind>,
) -> Result<Vec<User>, Error> {
    let mut query = Entity::find().filter(Column::TenantId.eq(Uuid::from(tenant_id)));

    if let Some(kind) = kind {
        query = query.filter(Column::Kind.eq(Kind::from(kind)));
    }

    let rows = query
        .order_by_asc(Column::CreatedAt)
        .all(db)
        .await
        .map_err(user_error)?;

    rows.into_iter()
        .map(TryInto::try_into)
        .collect::<anyhow::Result<Vec<_>>>()
        .map_err(Error::EngineError)
}

pub(super) async fn update(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: UserId,
    patch: UserPatch,
) -> Result<User, Error> {
    if patch == UserPatch::default() {
        let row = Entity::find_by_id((tenant_id.into(), id.into()))
            .one(db)
            .await
            .map_err(user_error)?
            .ok_or(Error::NotFound)?;

        return row.try_into().map_err(Error::EngineError);
    }

    let mut changes = ActiveModel::default();
    let mut query = revise(tenant_id, id);

    if let Some(display_name) = patch.display_name {
        changes.display_name = Set(display_name);
    }

    if let Some(role) = patch.role {
        changes.role = Set(role.into());
    }

    if let Some(status) = patch.status {
        changes.status = Set(status.into());
    }

    if let Some(details) = patch.details {
        match details {
            UserDetailsPatch::Human(human) => {
                query = query.filter(Column::Kind.eq(Kind::Human));
                changes.email_key = Set(Some(human.email.to_lowercase()));
                changes.email = Set(Some(human.email));
                changes.email_verified = Set(human.email_verified);
                changes.avatar_url = Set(human.avatar_url);
                changes.profile_synced_at = Set(Utc::now());
            }
            UserDetailsPatch::ServiceAccount { description } => {
                query = query.filter(Column::Kind.eq(Kind::ServiceAccount));

                if let Some(description) = description {
                    changes.description = Set(description);
                }
            }
            UserDetailsPatch::Agent {
                description,
                system_prompt,
                transport,
            } => {
                query = query.filter(Column::Kind.eq(Kind::Agent));

                if let Some(description) = description {
                    changes.description = Set(description);
                }

                if let Some(system_prompt) = system_prompt {
                    changes.system_prompt = Set(system_prompt);
                }

                if let Some(transport) = transport {
                    let transport_json =
                        serde_json::to_value(AgentTransportRecord::from(transport))
                            .map_err(|error| Error::EngineError(error.into()))?;

                    changes.agent_transport = Set(Some(transport_json));
                }
            }
        }
    }

    let row = query
        .set(changes)
        .exec_with_returning(db)
        .await
        .map_err(user_error)?
        .pop()
        .ok_or(Error::NotFound)?;

    row.try_into().map_err(Error::EngineError)
}

pub(crate) async fn get(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: UserId,
) -> Result<Option<User>, Error> {
    let row = Entity::find_by_id((tenant_id.into(), id.into()))
        .one(db)
        .await
        .map_err(user_error)?;

    row.map(TryInto::try_into)
        .transpose()
        .map_err(Error::EngineError)
}

pub(super) async fn find_by_identity(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    identity: &OIDCInfo,
) -> Result<Option<User>, Error> {
    let row = identity::Entity::find()
        .filter(identity::Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(identity::Column::Issuer.eq(&identity.issuer))
        .filter(identity::Column::Subject.eq(&identity.subject))
        .find_also_related(Entity)
        .one(db)
        .await
        .map_err(user_error)?;

    row.and_then(|(_, user)| user)
        .map(TryInto::try_into)
        .transpose()
        .map_err(Error::EngineError)
}

pub(super) async fn find_by_email(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    email: &str,
) -> Result<Option<User>, Error> {
    let row = Entity::find()
        .filter(Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(Column::EmailKey.eq(email.to_lowercase()))
        .one(db)
        .await
        .map_err(user_error)?;

    row.map(TryInto::try_into)
        .transpose()
        .map_err(Error::EngineError)
}

fn revise(tenant_id: TenantId, id: UserId) -> UpdateMany<Entity> {
    Entity::update_many()
        .filter(Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(Column::Id.eq(Uuid::from(id)))
        .col_expr(Column::Revision, Expr::col(Column::Revision).add(1))
}

pub(super) async fn create_identity(
    tx: &DatabaseTransaction,
    tenant_id: TenantId,
    user_id: UserId,
    identity: OIDCInfo,
) -> Result<UserIdentity, Error> {
    let model = identity::Model {
        tenant_id: tenant_id.into(),
        id: Uuid::new_v4(),
        user_id: user_id.into(),
        issuer: identity.issuer,
        subject: identity.subject,
        created_at: Utc::now(),
    };

    let row = identity::Entity::insert(identity::ActiveModel::from(model))
        .exec_with_returning(tx)
        .await
        .map_err(user_error)?;

    revise(tenant_id, user_id)
        .exec(tx)
        .await
        .map_err(user_error)?;

    Ok(row.into())
}

pub(super) async fn delete(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: UserId,
) -> Result<Option<User>, Error> {
    let row = Entity::delete_by_id((tenant_id.into(), id.into()))
        .exec_with_returning(db)
        .await
        .map_err(user_error)?;

    row.map(TryInto::try_into)
        .transpose()
        .map_err(Error::EngineError)
}
