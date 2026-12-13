use std::collections::HashMap;

use async_trait::async_trait;
use canopy_server_repositories::{
    plugin::PluginInstanceId,
    tenant::{
        AuthConfig, GroupId, NewTenant, NewUserGroup, Tenant, TenantId, TenantRepository,
        TenantRepositoryError as Error, TenantSlug, UserGroup,
    },
    users::UserId,
};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction, EntityTrait,
    QueryFilter, QueryOrder, QuerySelect, Select, SelectExt, Set,
    sea_query::{Expr, OnConflict, Query},
};
use uuid::Uuid;

use crate::{
    connection::begin_transaction,
    entities::{
        tenant::{ActiveModel, Column, Entity, Model},
        tenant_root_plugin as root, user_group, user_group_member,
    },
    error::tenant_error,
};

const MEMBER_BATCH_SIZE: usize = 250;

impl TryFrom<Model> for Tenant {
    type Error = anyhow::Error;

    fn try_from(model: Model) -> anyhow::Result<Self> {
        Ok(Self {
            id: model.id.into(),
            slug: model.slug.try_into()?,
            auth: serde_json::from_value(model.auth_config)?,
            root_plugin_instance: None,
        })
    }
}

async fn find(db: &impl ConnectionTrait, query: Select<Entity>) -> Result<Option<Tenant>, Error> {
    let row = query
        .find_also_related(root::Entity)
        .one(db)
        .await
        .map_err(tenant_error)?;

    let Some((model, root)) = row else {
        return Ok(None);
    };

    let mut tenant = Tenant::try_from(model).map_err(Error::EngineError)?;
    tenant.root_plugin_instance = root.map(|link| link.plugin_instance_id.into());

    Ok(Some(tenant))
}

pub struct SeaOrmTenantRepository {
    db: DatabaseConnection,
}

impl SeaOrmTenantRepository {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

#[async_trait]
impl TenantRepository for SeaOrmTenantRepository {
    async fn create(&self, new: NewTenant) -> Result<Tenant, Error> {
        let model = Model {
            id: Uuid::new_v4(),
            slug: new.slug.into(),
            auth_config: serde_json::to_value(new.auth)
                .map_err(|e| Error::EngineError(e.into()))?,
        };

        let saved = Entity::insert(ActiveModel::from(model))
            .exec_with_returning(&self.db)
            .await
            .map_err(tenant_error)?;

        saved.try_into().map_err(Error::EngineError)
    }

    async fn get(&self, id: TenantId) -> Result<Option<Tenant>, Error> {
        find(&self.db, Entity::find_by_id(Uuid::from(id))).await
    }

    async fn get_by_slug(&self, slug: &TenantSlug) -> Result<Option<Tenant>, Error> {
        find(
            &self.db,
            Entity::find().filter(Column::Slug.eq(slug.as_ref())),
        )
        .await
    }

    async fn update_auth_config(&self, id: TenantId, auth: AuthConfig) -> Result<Tenant, Error> {
        let model = ActiveModel {
            id: Set(id.into()),
            auth_config: Set(serde_json::to_value(auth).map_err(|e| Error::EngineError(e.into()))?),
            ..Default::default()
        };

        let tx = begin_transaction(&self.db).await.map_err(tenant_error)?;

        Entity::update(model)
            .exec(&tx)
            .await
            .map_err(tenant_error)?;

        let tenant = find(&tx, Entity::find_by_id(Uuid::from(id)))
            .await?
            .ok_or_else(|| Error::EngineError(anyhow::anyhow!("tenant not found")))?;

        tx.commit().await.map_err(tenant_error)?;

        Ok(tenant)
    }

    async fn set_root_plugin_instance(
        &self,
        id: TenantId,
        root_plugin_instance: Option<PluginInstanceId>,
    ) -> Result<Tenant, Error> {
        let tx = begin_transaction(&self.db).await.map_err(tenant_error)?;

        if let Some(instance) = root_plugin_instance {
            let link = root::Model {
                tenant_id: id.into(),
                plugin_instance_id: instance.into(),
            };

            root::Entity::insert(root::ActiveModel::from(link))
                .on_conflict(
                    OnConflict::column(root::Column::TenantId)
                        .update_column(root::Column::PluginInstanceId)
                        .to_owned(),
                )
                .exec_without_returning(&tx)
                .await
                .map_err(tenant_error)?;
        } else {
            root::Entity::delete_by_id(Uuid::from(id))
                .exec(&tx)
                .await
                .map_err(tenant_error)?;
        }

        let tenant = find(&tx, Entity::find_by_id(Uuid::from(id)))
            .await?
            .ok_or_else(|| Error::EngineError(anyhow::anyhow!("tenant not found")))?;

        tx.commit().await.map_err(tenant_error)?;

        Ok(tenant)
    }

    async fn delete(&self, id: TenantId) -> Result<Option<Tenant>, Error> {
        let tx = begin_transaction(&self.db).await.map_err(tenant_error)?;
        let tenant = find(&tx, Entity::find_by_id(Uuid::from(id))).await?;

        Entity::delete_by_id(Uuid::from(id))
            .exec(&tx)
            .await
            .map_err(tenant_error)?;

        tx.commit().await.map_err(tenant_error)?;

        Ok(tenant)
    }

    async fn create_group(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
        group: NewUserGroup,
    ) -> Result<UserGroup, Error> {
        let tx = begin_transaction(&self.db).await.map_err(tenant_error)?;

        let tenant = Uuid::from(tenant_id);
        let id = Uuid::new_v4();

        let model = user_group::ActiveModel {
            tenant_id: Set(tenant),
            id: Set(id),
            created_by: Set(actor_id.into()),
            name: Set(group.name),
        };

        user_group::Entity::insert(model)
            .exec(&tx)
            .await
            .map_err(tenant_error)?;

        replace_group_members(&tx, tenant, id, group.users).await?;

        let saved = load_group(&tx, tenant, id).await?.ok_or(Error::NotFound)?;

        tx.commit().await.map_err(tenant_error)?;

        Ok(saved)
    }

    async fn get_group(
        &self,
        tenant_id: TenantId,
        id: GroupId,
    ) -> Result<Option<UserGroup>, Error> {
        load_group(&self.db, tenant_id.into(), id.into()).await
    }

    async fn list_groups(&self, tenant_id: TenantId) -> Result<Vec<UserGroup>, Error> {
        let tenant = Uuid::from(tenant_id);

        let groups = user_group::Entity::find()
            .filter(user_group::Column::TenantId.eq(tenant))
            .order_by_asc(user_group::Column::Name)
            .order_by_asc(user_group::Column::Id)
            .all(&self.db)
            .await
            .map_err(tenant_error)?;

        if groups.is_empty() {
            return Ok(Vec::new());
        }

        let members = user_group_member::Entity::find()
            .filter(user_group_member::Column::TenantId.eq(tenant))
            .order_by_asc(user_group_member::Column::UserId)
            .all(&self.db)
            .await
            .map_err(tenant_error)?;

        let mut by_group: HashMap<Uuid, Vec<UserId>> = HashMap::new();

        for member in members {
            by_group
                .entry(member.group_id)
                .or_default()
                .push(member.user_id.into());
        }

        Ok(groups
            .into_iter()
            .map(|group| UserGroup {
                id: group.id.into(),
                name: group.name,
                users: by_group.remove(&group.id).unwrap_or_default(),
            })
            .collect())
    }

    async fn update_group(
        &self,
        tenant_id: TenantId,
        id: GroupId,
        group: NewUserGroup,
    ) -> Result<UserGroup, Error> {
        let tx = begin_transaction(&self.db).await.map_err(tenant_error)?;

        let tenant = Uuid::from(tenant_id);
        let group_id = Uuid::from(id);

        let result = user_group::Entity::update_many()
            .filter(user_group::Column::TenantId.eq(tenant))
            .filter(user_group::Column::Id.eq(group_id))
            .col_expr(user_group::Column::Name, Expr::val(group.name))
            .exec(&tx)
            .await
            .map_err(tenant_error)?;

        if result.rows_affected == 0 {
            return Err(Error::NotFound);
        }

        replace_group_members(&tx, tenant, group_id, group.users).await?;

        let saved = load_group(&tx, tenant, group_id)
            .await?
            .ok_or(Error::NotFound)?;

        tx.commit().await.map_err(tenant_error)?;

        Ok(saved)
    }

    async fn delete_group(
        &self,
        tenant_id: TenantId,
        id: GroupId,
    ) -> Result<Option<UserGroup>, Error> {
        let tx = begin_transaction(&self.db).await.map_err(tenant_error)?;
        let tenant = Uuid::from(tenant_id);
        let group_id = Uuid::from(id);

        let existing = load_group(&tx, tenant, group_id).await?;

        if existing.is_some() {
            user_group::Entity::delete_by_id((tenant, group_id))
                .exec(&tx)
                .await
                .map_err(tenant_error)?;
        }

        tx.commit().await.map_err(tenant_error)?;

        Ok(existing)
    }

    async fn is_user_in_any_group(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        groups: &[GroupId],
    ) -> Result<bool, Error> {
        if groups.is_empty() {
            return Ok(false);
        }

        let group_ids: Vec<Uuid> = groups.iter().copied().map(Into::into).collect();

        user_group_member::Entity::find()
            .filter(user_group_member::Column::TenantId.eq(Uuid::from(tenant_id)))
            .filter(user_group_member::Column::UserId.eq(Uuid::from(user_id)))
            .filter(user_group_member::Column::GroupId.is_in(group_ids))
            .exists(&self.db)
            .await
            .map_err(tenant_error)
    }
}

async fn load_group(
    db: &impl ConnectionTrait,
    tenant: Uuid,
    group_id: Uuid,
) -> Result<Option<UserGroup>, Error> {
    let Some(group) = user_group::Entity::find_by_id((tenant, group_id))
        .one(db)
        .await
        .map_err(tenant_error)?
    else {
        return Ok(None);
    };

    let users = user_group_member::Entity::find()
        .select_only()
        .column(user_group_member::Column::UserId)
        .filter(user_group_member::Column::TenantId.eq(tenant))
        .filter(user_group_member::Column::GroupId.eq(group_id))
        .order_by_asc(user_group_member::Column::UserId)
        .into_tuple::<Uuid>()
        .all(db)
        .await
        .map_err(tenant_error)?;

    Ok(Some(UserGroup {
        id: group.id.into(),
        name: group.name,
        users: users.into_iter().map(Into::into).collect(),
    }))
}

async fn replace_group_members(
    tx: &DatabaseTransaction,
    tenant: Uuid,
    group_id: Uuid,
    users: Vec<UserId>,
) -> Result<(), Error> {
    use user_group_member::Column;

    user_group_member::Entity::delete_many()
        .filter(Column::TenantId.eq(tenant))
        .filter(Column::GroupId.eq(group_id))
        .exec(tx)
        .await
        .map_err(tenant_error)?;

    for chunk in users.chunks(MEMBER_BATCH_SIZE) {
        let mut insert = Query::insert();

        insert
            .into_table(user_group_member::Entity)
            .columns([Column::TenantId, Column::GroupId, Column::UserId])
            .on_conflict(OnConflict::new().do_nothing().to_owned());

        for user in chunk {
            insert
                .values([
                    Expr::val(tenant),
                    Expr::val(group_id),
                    Expr::val(Uuid::from(*user)),
                ])
                .map_err(|error| Error::EngineError(error.into()))?;
        }

        tx.execute(&insert).await.map_err(tenant_error)?;
    }

    Ok(())
}
