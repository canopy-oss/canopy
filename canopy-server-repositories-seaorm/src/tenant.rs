use std::collections::HashMap;

use async_trait::async_trait;
use canopy_server_repositories::{
    plugin::{InstalledPlugin, NewPluginInstance, PluginInstance, PluginInstanceId, PluginName},
    tenant::{
        AuthConfig, GroupId, NewTenant, NewUserGroup, Tenant, TenantCreationTransaction, TenantId,
        TenantRepository, TenantRepositoryError as Error, TenantSlug, UserGroup,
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
    plugin::queries as plugin_queries,
};

const MEMBER_BATCH_SIZE: usize = 250;

fn hydrate_tenant(model: Model, root: Option<root::Model>) -> Result<Tenant, Error> {
    let root_plugin_instance =
        root.map(|link| link.plugin_instance_id.into())
            .ok_or_else(|| {
                Error::EngineError(anyhow::anyhow!(
                    "tenant {} missing root plugin instance",
                    model.id
                ))
            })?;

    Ok(Tenant {
        id: model.id.into(),
        slug: model
            .slug
            .try_into()
            .map_err(|error| Error::EngineError(anyhow::Error::from(error)))?,
        auth: serde_json::from_value(model.auth_config)
            .map_err(|error| Error::EngineError(error.into()))?,
        root_plugin_instance,
    })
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

    Ok(Some(hydrate_tenant(model, root)?))
}

struct SeaOrmTenantCreationTransaction {
    tx: DatabaseTransaction,
    tenant_id: TenantId,
    slug: TenantSlug,
    auth: AuthConfig,
    root_plugin_instance: Option<PluginInstanceId>,
}

#[async_trait]
impl TenantCreationTransaction for SeaOrmTenantCreationTransaction {
    fn tenant_id(&self) -> TenantId {
        self.tenant_id
    }

    async fn get_default_plugin(
        &mut self,
        name: &PluginName,
    ) -> Result<Option<InstalledPlugin>, Error> {
        plugin_queries::get_default_plugin(&self.tx, name)
            .await
            .map_err(|error| Error::EngineError(error.into()))
    }

    async fn set_root_plugin_instance(
        &mut self,
        actor_id: UserId,
        instance: NewPluginInstance,
    ) -> Result<PluginInstance, Error> {
        if instance.parent.is_some() {
            return Err(Error::EngineError(anyhow::anyhow!(
                "root plugin instance cannot have a parent"
            )));
        }

        let created = plugin_queries::create_instance(&self.tx, self.tenant_id, actor_id, instance)
            .await
            .map_err(|error| Error::EngineError(error.into()))?;

        plugin_queries::set_root_plugin_instance(&self.tx, self.tenant_id, created.id)
            .await
            .map_err(|error| Error::EngineError(error.into()))?;

        self.root_plugin_instance = Some(created.id);

        Ok(created)
    }

    async fn commit(self: Box<Self>) -> Result<Tenant, Error> {
        let root_plugin_instance = self.root_plugin_instance.ok_or_else(|| {
            Error::EngineError(anyhow::anyhow!(
                "tenant creation requires a root plugin instance"
            ))
        })?;

        self.tx.commit().await.map_err(tenant_error)?;

        Ok(Tenant {
            id: self.tenant_id,
            slug: self.slug,
            auth: self.auth,
            root_plugin_instance,
        })
    }

    async fn rollback(self: Box<Self>) -> Result<(), Error> {
        self.tx.rollback().await.map_err(tenant_error)
    }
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
    async fn begin_create(
        &self,
        new: NewTenant,
    ) -> Result<Box<dyn TenantCreationTransaction>, Error> {
        let tx = begin_transaction(&self.db).await.map_err(tenant_error)?;

        let tenant_id = TenantId::from(Uuid::new_v4());
        let model = Model {
            id: tenant_id.into(),
            slug: new.slug.clone().into(),
            auth_config: serde_json::to_value(&new.auth)
                .map_err(|e| Error::EngineError(e.into()))?,
        };

        Entity::insert(ActiveModel::from(model))
            .exec(&tx)
            .await
            .map_err(tenant_error)?;

        Ok(Box::new(SeaOrmTenantCreationTransaction {
            tx,
            tenant_id,
            slug: new.slug,
            auth: new.auth,
            root_plugin_instance: None,
        }))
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

    async fn list(&self) -> Result<Vec<Tenant>, Error> {
        let rows = Entity::find()
            .order_by_asc(Column::Slug)
            .find_also_related(root::Entity)
            .all(&self.db)
            .await
            .map_err(tenant_error)?;

        rows.into_iter()
            .map(|(model, root)| hydrate_tenant(model, root))
            .collect()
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
        root_plugin_instance: PluginInstanceId,
    ) -> Result<Tenant, Error> {
        let tx = begin_transaction(&self.db).await.map_err(tenant_error)?;

        let link = root::Model {
            tenant_id: id.into(),
            plugin_instance_id: root_plugin_instance.into(),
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
