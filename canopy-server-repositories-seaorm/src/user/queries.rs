use canopy_server_repositories::{
    tenant::TenantId,
    users::{
        NewServiceAccount, OIDCInfo, Profile, ServiceAccountPatch, User, UserId, UserIdentity,
        UserKind, UserRepositoryError as Error, UserRole, UserStatus,
    },
};
use chrono::Utc;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder, Set,
    UpdateMany,
    sea_query::{Expr, ExprTrait},
};
use uuid::Uuid;

use crate::{
    entities::{
        user::{ActiveModel, Column, Entity, Kind, Model, Role, Status},
        user_identity as identity,
    },
    error::user_error,
};

impl From<UserKind> for Kind {
    fn from(value: UserKind) -> Self {
        match value {
            UserKind::Human => Self::Human,
            UserKind::ServiceAccount => Self::ServiceAccount,
        }
    }
}

impl From<Kind> for UserKind {
    fn from(value: Kind) -> Self {
        match value {
            Kind::Human => Self::Human,
            Kind::ServiceAccount => Self::ServiceAccount,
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
        let kind = UserKind::from(model.kind);

        let email = match kind {
            UserKind::Human => model
                .email
                .ok_or_else(|| anyhow::anyhow!("human user missing email"))?,
            UserKind::ServiceAccount => String::new(),
        };

        Ok(Self {
            id: model.id.into(),
            kind,
            role: model.role.into(),
            status: match model.status {
                Status::Active => UserStatus::Active,
                Status::Inactive => UserStatus::Inactive,
            },
            revision: model.revision.try_into()?,
            profile: Profile {
                display_name: model.display_name,
                email,
                email_verified: model.email_verified,
                avatar_url: model.avatar_url,
            },
            description: model.description,
            created_by: model.created_by.map(Into::into),
            created_at: model.created_at,
            profile_synced_at: model.profile_synced_at,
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

impl From<Profile> for ActiveModel {
    fn from(profile: Profile) -> Self {
        Self {
            display_name: Set(profile.display_name),
            email_key: Set(Some(profile.email.to_lowercase())),
            email: Set(Some(profile.email)),
            email_verified: Set(profile.email_verified),
            avatar_url: Set(profile.avatar_url),
            profile_synced_at: Set(Utc::now()),
            ..Default::default()
        }
    }
}

pub(super) async fn create(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    profile: Profile,
) -> Result<User, Error> {
    let mut model = ActiveModel::from(profile);
    model.id = Set(Uuid::new_v4());
    model.tenant_id = Set(tenant_id.into());
    model.kind = Set(Kind::Human);
    model.status = Set(Status::Active);
    model.role = Set(Role::Member);
    model.revision = Set(1);
    model.created_at = model.profile_synced_at.clone();

    let row = Entity::insert(model)
        .exec_with_returning(db)
        .await
        .map_err(user_error)?;

    row.try_into().map_err(Error::EngineError)
}

pub(super) async fn create_service_account(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    service_account: NewServiceAccount,
) -> Result<User, Error> {
    let now = Utc::now();

    let model = ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(tenant_id.into()),
        kind: Set(Kind::ServiceAccount),
        status: Set(Status::Active),
        role: Set(service_account.role.into()),
        revision: Set(1),
        display_name: Set(service_account.display_name),
        email: Set(None),
        email_key: Set(None),
        email_verified: Set(false),
        avatar_url: Set(None),
        description: Set(service_account.description),
        created_by: Set(service_account.created_by.map(Into::into)),
        created_at: Set(now),
        profile_synced_at: Set(now),
    };

    let row = Entity::insert(model)
        .exec_with_returning(db)
        .await
        .map_err(user_error)?;

    row.try_into().map_err(Error::EngineError)
}

pub(super) async fn list_service_accounts(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
) -> Result<Vec<User>, Error> {
    let rows = Entity::find()
        .filter(Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(Column::Kind.eq(Kind::ServiceAccount))
        .order_by_asc(Column::CreatedAt)
        .all(db)
        .await
        .map_err(user_error)?;

    rows.into_iter()
        .map(TryInto::try_into)
        .collect::<anyhow::Result<Vec<_>>>()
        .map_err(Error::EngineError)
}

pub(super) async fn update_service_account(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: UserId,
    patch: ServiceAccountPatch,
) -> Result<User, Error> {
    if patch == ServiceAccountPatch::default() {
        let row = Entity::find_by_id((tenant_id.into(), id.into()))
            .filter(Column::Kind.eq(Kind::ServiceAccount))
            .one(db)
            .await
            .map_err(user_error)?
            .ok_or(Error::NotFound)?;

        return row.try_into().map_err(Error::EngineError);
    }

    let mut changes = ActiveModel::default();

    if let Some(display_name) = patch.display_name {
        changes.display_name = Set(display_name);
    }

    if let Some(description) = patch.description {
        changes.description = Set(description);
    }

    if let Some(role) = patch.role {
        changes.role = Set(role.into());
    }

    if let Some(status) = patch.status {
        changes.status = Set(status.into());
    }

    let row = revise(tenant_id, id)
        .filter(Column::Kind.eq(Kind::ServiceAccount))
        .set(changes)
        .exec_with_returning(db)
        .await
        .map_err(user_error)?
        .pop()
        .ok_or(Error::NotFound)?;

    row.try_into().map_err(Error::EngineError)
}

pub(super) async fn delete_service_account(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: UserId,
) -> Result<Option<User>, Error> {
    let row = Entity::delete_many()
        .filter(Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(Column::Id.eq(Uuid::from(id)))
        .filter(Column::Kind.eq(Kind::ServiceAccount))
        .exec_with_returning(db)
        .await
        .map_err(user_error)?
        .pop();

    row.map(TryInto::try_into)
        .transpose()
        .map_err(Error::EngineError)
}

pub(super) async fn get(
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

async fn update(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: UserId,
    changes: ActiveModel,
) -> Result<User, Error> {
    let row = revise(tenant_id, id)
        .set(changes)
        .exec_with_returning(db)
        .await
        .map_err(user_error)?
        .pop()
        .ok_or(Error::NotFound)?;

    row.try_into().map_err(Error::EngineError)
}

pub(super) async fn update_profile(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: UserId,
    profile: Profile,
) -> Result<User, Error> {
    let row = revise(tenant_id, id)
        .filter(Column::Kind.eq(Kind::Human))
        .set(ActiveModel::from(profile))
        .exec_with_returning(db)
        .await
        .map_err(user_error)?
        .pop()
        .ok_or(Error::NotFound)?;

    row.try_into().map_err(Error::EngineError)
}

pub(super) async fn update_status(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: UserId,
    status: UserStatus,
) -> Result<User, Error> {
    let changes = ActiveModel {
        status: Set(status.into()),
        ..Default::default()
    };

    update(db, tenant_id, id, changes).await
}

pub(super) async fn update_role(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: UserId,
    role: UserRole,
) -> Result<User, Error> {
    let changes = ActiveModel {
        role: Set(role.into()),
        ..Default::default()
    };

    update(db, tenant_id, id, changes).await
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
