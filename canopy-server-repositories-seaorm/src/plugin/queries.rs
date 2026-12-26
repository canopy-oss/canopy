use std::{
    collections::{BTreeMap, HashSet},
    num::NonZeroU16,
};

use canopy_server_repositories::{
    plugin::{
        AccessMode, AccessScope, ChildPage, ChildQuery, CollectionKey, CompositeKey, Direction,
        InstalledPlugin, InstanceAccess, JsonObject, NewInstalledPlugin, NewPluginInstance, Object,
        ObjectPage, PluginDigest, PluginInstance, PluginInstanceId, PluginName, PluginPolicy,
        PluginRepositoryError as Error, Put, Query, RangeKey, merge_patch,
    },
    tenant::TenantId,
    users::UserId,
};
use chrono::{DateTime, Utc};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseTransaction, DbBackend, EntityTrait,
    FromQueryResult, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, QueryTrait, Select, Set,
    Statement,
    sea_query::{Expr, ExprTrait, OnConflict, Order, Query as SqlQuery},
};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    entities::{
        default_plugin, disabled_default_plugin, installed_plugin, plugin_blob, plugin_group,
        plugin_instance::{self as instance, AccessMode as Mode},
        plugin_object as object, plugin_user, tenant, tenant_root_plugin, user, user_group_member,
    },
    error::plugin_error,
};

const MEMBER_BATCH_SIZE: usize = 250;

const FACTS: &str = "
    (EXISTS (SELECT 1 FROM plugin_users m
             WHERE m.tenant_id = i.tenant_id AND m.plugin_instance_id = i.id AND m.user_id = u.id)
     OR EXISTS (SELECT 1 FROM plugin_groups g JOIN user_group_members m
                ON m.tenant_id = g.tenant_id AND m.group_id = g.group_id
                WHERE g.tenant_id = i.tenant_id AND g.plugin_instance_id = i.id AND m.user_id = u.id))
    AS member";

const ACTIVE_USER: &str = "
    JOIN users u ON u.tenant_id = i.tenant_id AND u.id = $3 AND u.status = 'active'";

fn into_object(value: Value, field: &str) -> anyhow::Result<JsonObject> {
    match value {
        Value::Object(map) => Ok(map),
        _ => anyhow::bail!("plugin instance {field} must be a JSON object"),
    }
}

impl TryFrom<instance::Model> for PluginInstance {
    type Error = anyhow::Error;

    fn try_from(row: instance::Model) -> anyhow::Result<Self> {
        Ok(Self {
            id: row.id.into(),
            plugin: row.name.parse()?,
            parent: row.parent_id.map(Into::into),
            config: into_object(row.config, "config")?,
            metadata: into_object(row.metadata, "metadata")?,
            created_at: row.created_at,
            updated_at: row.updated_at,
            created_by: row.created_by.into(),
            updated_by: row.updated_by.into(),
        })
    }
}

impl TryFrom<object::Model> for Object {
    type Error = anyhow::Error;

    fn try_from(row: object::Model) -> anyhow::Result<Self> {
        let range_key = if row.range_key.is_empty() {
            None
        } else {
            Some(RangeKey::new(row.range_key)?)
        };

        Ok(Self {
            key: CompositeKey::new(CollectionKey::new(row.collection_key)?, range_key),
            revision: row.revision.try_into()?,
            created_at: row.created_at,
            updated_at: Some(row.updated_at),
            created_by: row.created_by.into(),
            updated_by: row.updated_by.into(),
            value: row.value,
        })
    }
}

pub(crate) async fn create_instance(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    actor_id: UserId,
    new: NewPluginInstance,
) -> Result<PluginInstance, Error> {
    let now = Utc::now();

    let model = instance::Model {
        tenant_id: tenant_id.into(),
        id: Uuid::new_v4(),
        name: new.plugin.to_string(),
        parent_id: new.parent.map(Into::into),
        access_mode: if new.parent.is_some() {
            instance::AccessMode::Inherited
        } else {
            instance::AccessMode::Public
        },
        config: Value::Object(new.config),
        metadata: Value::Object(new.metadata),
        created_at: now,
        updated_at: now,
        created_by: actor_id.into(),
        updated_by: actor_id.into(),
    };

    let row = instance::Entity::insert(instance::ActiveModel::from(model))
        .exec_with_returning(db)
        .await
        .map_err(plugin_error)?;

    row.try_into().map_err(Error::EngineError)
}

pub(super) async fn get_instance(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: PluginInstanceId,
) -> Result<Option<PluginInstance>, Error> {
    let row = instance::Entity::find_by_id((tenant_id.into(), id.into()))
        .one(db)
        .await
        .map_err(plugin_error)?;

    row.map(TryInto::try_into)
        .transpose()
        .map_err(Error::EngineError)
}

pub(super) async fn delete_instance(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: PluginInstanceId,
) -> Result<Option<PluginInstance>, Error> {
    let row = instance::Entity::delete_by_id((tenant_id.into(), id.into()))
        .exec_with_returning(db)
        .await
        .map_err(plugin_error)?;

    row.map(TryInto::try_into)
        .transpose()
        .map_err(Error::EngineError)
}

pub(super) enum Document {
    Config,
    Metadata,
}

pub(super) async fn patch_instance(
    tx: &DatabaseTransaction,
    tenant_id: TenantId,
    actor_id: UserId,
    id: PluginInstanceId,
    document: Document,
    patch: JsonObject,
) -> Result<PluginInstance, Error> {
    let mut row = instance::Entity::find_by_id((tenant_id.into(), id.into()))
        .one(tx)
        .await
        .map_err(plugin_error)?
        .ok_or(Error::NotFound)?;

    let mut changes = instance::ActiveModel {
        tenant_id: Set(tenant_id.into()),
        id: Set(id.into()),
        updated_by: Set(actor_id.into()),
        updated_at: Set(Utc::now()),
        ..Default::default()
    };

    let (current, field, name) = match document {
        Document::Config => (&mut row.config, &mut changes.config, "config"),
        Document::Metadata => (&mut row.metadata, &mut changes.metadata, "metadata"),
    };

    let mut map = into_object(current.take(), name).map_err(Error::EngineError)?;

    merge_patch(&mut map, &patch);
    *field = Set(Value::Object(map));

    let updated = instance::Entity::update(changes)
        .exec(tx)
        .await
        .map_err(plugin_error)?;

    updated.try_into().map_err(Error::EngineError)
}

pub(super) async fn put_object(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    instance_id: PluginInstanceId,
    actor_id: UserId,
    put: Put,
) -> Result<Object, Error> {
    use object::Column;

    let now = Utc::now();

    let model = object::Model {
        tenant_id: tenant_id.into(),
        plugin_instance_id: instance_id.into(),
        collection_key: put.key.collection_key.into(),
        range_key: put.key.range_key.map(String::from).unwrap_or_default(),
        revision: 1,
        created_at: now,
        updated_at: now,
        created_by: actor_id.into(),
        updated_by: actor_id.into(),
        value: put.value,
    };

    let conflict = OnConflict::columns([
        Column::TenantId,
        Column::PluginInstanceId,
        Column::CollectionKey,
        Column::RangeKey,
    ])
    .value(
        Column::Revision,
        Expr::col((object::Entity, Column::Revision)).add(1),
    )
    .update_columns([Column::UpdatedAt, Column::UpdatedBy, Column::Value])
    .to_owned();

    let row = object::Entity::insert(object::ActiveModel::from(model))
        .on_conflict(conflict)
        .exec_with_returning(db)
        .await
        .map_err(plugin_error)?;

    row.try_into().map_err(Error::EngineError)
}

fn object_id(
    tenant_id: TenantId,
    instance_id: PluginInstanceId,
    key: CompositeKey,
) -> (Uuid, Uuid, String, String) {
    (
        tenant_id.into(),
        instance_id.into(),
        key.collection_key.into(),
        key.range_key.map(String::from).unwrap_or_default(),
    )
}

pub(super) async fn get_object(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    instance_id: PluginInstanceId,
    key: CompositeKey,
) -> Result<Option<Object>, Error> {
    let row = object::Entity::find_by_id(object_id(tenant_id, instance_id, key))
        .one(db)
        .await
        .map_err(plugin_error)?;

    row.map(TryInto::try_into)
        .transpose()
        .map_err(Error::EngineError)
}

pub(super) async fn query_objects(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    instance_id: PluginInstanceId,
    request: Query,
    max_page_size: NonZeroU16,
) -> Result<ObjectPage, Error> {
    use object::Column;

    if request.limit > max_page_size {
        return Err(Error::InvalidRequest(anyhow::anyhow!(
            "page limit {} exceeds configured maximum of {}",
            request.limit,
            max_page_size,
        )));
    }

    let range = request.range.unwrap_or_default();

    let mut query = object::Entity::find()
        .filter(Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(Column::PluginInstanceId.eq(Uuid::from(instance_id)))
        .filter(Column::CollectionKey.eq(String::from(request.collection_key)));

    if let Some(start) = range.start {
        query = query.filter(Column::RangeKey.gte(String::from(start)));
    } else if range.end.is_some() {
        query = query.filter(Column::RangeKey.gt(""));
    }

    if let Some(end) = range.end {
        query = query.filter(Column::RangeKey.lt(String::from(end)));
    }

    if let Some(cursor) = request.after {
        let key = cursor.range_key.map(String::from).unwrap_or_default();

        query = query.filter(match request.direction {
            Direction::Asc => Column::RangeKey.gt(key),
            Direction::Desc => Column::RangeKey.lt(key),
        });
    }

    let limit = request.limit.get();

    let order = match request.direction {
        Direction::Asc => Order::Asc,
        Direction::Desc => Order::Desc,
    };

    let mut rows = query
        .order_by(Column::RangeKey, order)
        .limit(u64::from(limit) + 1)
        .all(db)
        .await
        .map_err(plugin_error)?;

    let has_more = rows.len() > usize::from(limit);
    rows.truncate(usize::from(limit));

    let objects = rows
        .into_iter()
        .map(TryInto::try_into)
        .collect::<Result<Vec<_>, _>>()
        .map_err(Error::EngineError)?;

    let next = objects.last().filter(|_| has_more).map(Into::into);

    Ok(ObjectPage { objects, next })
}

pub(super) async fn delete_object(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    instance_id: PluginInstanceId,
    key: CompositeKey,
) -> Result<Option<Object>, Error> {
    let row = object::Entity::delete_by_id(object_id(tenant_id, instance_id, key))
        .exec_with_returning(db)
        .await
        .map_err(plugin_error)?;

    row.map(TryInto::try_into)
        .transpose()
        .map_err(Error::EngineError)
}

impl From<Mode> for AccessMode {
    fn from(value: Mode) -> Self {
        match value {
            Mode::Public => Self::Public,
            Mode::Membership => Self::Membership,
            Mode::Inherited => Self::Inherited,
        }
    }
}

#[derive(FromQueryResult)]
struct Facts {
    id: Uuid,
    access_mode: Mode,
    member: bool,
}

impl From<Facts> for InstanceAccess {
    fn from(row: Facts) -> Self {
        Self {
            id: row.id.into(),
            mode: row.access_mode.into(),
            member: row.member,
        }
    }
}

pub(super) async fn access(
    db: &impl ConnectionTrait,
    tenant: TenantId,
    actor: UserId,
    id: PluginInstanceId,
    scope: AccessScope,
) -> Result<Vec<InstanceAccess>, Error> {
    let relation = match scope {
        AccessScope::Ancestors => {
            "next.id = current.parent_id AND current.access_mode = 'inherited'"
        }
        AccessScope::Subtree => "next.parent_id = current.id",
    };

    let sql = format!(
        "
        WITH RECURSIVE nodes AS (
            SELECT id, parent_id, access_mode FROM plugin_instances WHERE tenant_id = $1 AND id = $2
            UNION
            SELECT next.id, next.parent_id, next.access_mode
            FROM plugin_instances next JOIN nodes current ON {relation}
            WHERE next.tenant_id = $1
        )
        SELECT i.id, i.access_mode, {FACTS} FROM plugin_instances i JOIN nodes n ON n.id = i.id
        {ACTIVE_USER} WHERE i.tenant_id = $1"
    );

    let statement = Statement::from_sql_and_values(
        db.get_database_backend(),
        sql,
        [
            Uuid::from(tenant).into(),
            Uuid::from(id).into(),
            Uuid::from(actor).into(),
        ],
    );

    let rows = Facts::find_by_statement(statement)
        .all(db)
        .await
        .map_err(plugin_error)?;

    Ok(rows.into_iter().map(Into::into).collect())
}

#[derive(FromQueryResult)]
struct PolicyNode {
    id: Uuid,
    access_mode: Mode,
}

pub(super) async fn effective_policy(
    db: &impl ConnectionTrait,
    tenant: TenantId,
    id: PluginInstanceId,
) -> Result<PluginPolicy, Error> {
    let tenant = Uuid::from(tenant);

    let sql = "
        WITH RECURSIVE nodes AS (
            SELECT id, parent_id, access_mode FROM plugin_instances WHERE tenant_id = $1 AND id = $2
            UNION
            SELECT next.id, next.parent_id, next.access_mode
            FROM plugin_instances next
            JOIN nodes current ON next.id = current.parent_id AND current.access_mode = 'inherited'
            WHERE next.tenant_id = $1
        )
        SELECT id, access_mode FROM nodes WHERE access_mode != 'inherited' LIMIT 1";

    let statement = Statement::from_sql_and_values(
        db.get_database_backend(),
        sql,
        [tenant.into(), Uuid::from(id).into()],
    );

    let node = PolicyNode::find_by_statement(statement)
        .one(db)
        .await
        .map_err(plugin_error)?
        .ok_or(Error::NotFound)?;

    match node.access_mode {
        Mode::Public => Ok(PluginPolicy::Public),
        Mode::Inherited => Err(Error::EngineError(anyhow::anyhow!(
            "resolved policy cannot be inherited"
        ))),
        Mode::Membership => {
            let users = plugin_user::Entity::find()
                .select_only()
                .column(plugin_user::Column::UserId)
                .filter(plugin_user::Column::TenantId.eq(tenant))
                .filter(plugin_user::Column::PluginInstanceId.eq(node.id))
                .into_tuple::<Uuid>()
                .all(db)
                .await
                .map_err(plugin_error)?;

            let groups = plugin_group::Entity::find()
                .select_only()
                .column(plugin_group::Column::GroupId)
                .filter(plugin_group::Column::TenantId.eq(tenant))
                .filter(plugin_group::Column::PluginInstanceId.eq(node.id))
                .into_tuple::<Uuid>()
                .all(db)
                .await
                .map_err(plugin_error)?;

            Ok(PluginPolicy::Membership {
                users: users.into_iter().map(Into::into).collect(),
                groups: groups.into_iter().map(Into::into).collect(),
            })
        }
    }
}

fn active_actor(tenant: Uuid, actor: Uuid) -> Select<user::Entity> {
    user::Entity::find_by_id((tenant, actor)).filter(user::Column::Status.eq(user::Status::Active))
}

/// Visibility of a direct child of an authorized parent.
fn visible_child(tenant: Uuid, actor: Uuid) -> Condition {
    use instance::Column;

    let direct = plugin_user::Entity::find()
        .select_only()
        .column(plugin_user::Column::PluginInstanceId)
        .filter(plugin_user::Column::TenantId.eq(tenant))
        .filter(plugin_user::Column::UserId.eq(actor))
        .into_query();

    let groups = user_group_member::Entity::find()
        .select_only()
        .column(user_group_member::Column::GroupId)
        .filter(user_group_member::Column::TenantId.eq(tenant))
        .filter(user_group_member::Column::UserId.eq(actor))
        .into_query();

    let shared = plugin_group::Entity::find()
        .select_only()
        .column(plugin_group::Column::PluginInstanceId)
        .filter(plugin_group::Column::TenantId.eq(tenant))
        .filter(plugin_group::Column::GroupId.in_subquery(groups))
        .into_query();

    let member = Condition::any()
        .add(Column::Id.in_subquery(direct))
        .add(Column::Id.in_subquery(shared));

    Condition::any()
        .add(Column::AccessMode.is_in([Mode::Public, Mode::Inherited]))
        .add(
            Condition::all()
                .add(Column::AccessMode.eq(Mode::Membership))
                .add(member),
        )
}

pub(super) async fn list_children(
    db: &DatabaseTransaction,
    tenant: TenantId,
    actor: UserId,
    parent: PluginInstanceId,
    request: ChildQuery,
    max_page_size: NonZeroU16,
) -> Result<ChildPage, Error> {
    use instance::Column;

    if request.limit > max_page_size {
        return Err(Error::InvalidRequest(anyhow::anyhow!(
            "page limit {} exceeds configured maximum of {}",
            request.limit,
            max_page_size,
        )));
    }

    let tenant = Uuid::from(tenant);
    let actor = Uuid::from(actor);
    let limit = request.limit.get();

    let mut query = instance::Entity::find()
        .filter(Column::TenantId.eq(tenant))
        .filter(Column::ParentId.eq(Uuid::from(parent)))
        .filter(Expr::exists(active_actor(tenant, actor).into_query()))
        .filter(visible_child(tenant, actor));

    if let Some(plugin) = request.plugin {
        query = query.filter(Column::Name.eq(plugin.to_string()));
    }

    if let Some(cursor) = request.after {
        let same_time = Condition::all()
            .add(Column::CreatedAt.eq(cursor.created_at))
            .add(Column::Id.gt(Uuid::from(cursor.id)));

        query = query.filter(
            Condition::any()
                .add(Column::CreatedAt.gt(cursor.created_at))
                .add(same_time),
        );
    }

    let mut rows = query
        .order_by_asc(Column::CreatedAt)
        .order_by_asc(Column::Id)
        .limit(u64::from(limit) + 1)
        .all(db)
        .await
        .map_err(plugin_error)?;

    let has_more = rows.len() > usize::from(limit);
    rows.truncate(usize::from(limit));

    let children = rows
        .into_iter()
        .map(TryInto::try_into)
        .collect::<Result<Vec<_>, _>>()
        .map_err(Error::EngineError)?;

    let next = children.last().filter(|_| has_more).map(Into::into);

    Ok(ChildPage { children, next })
}

async fn replace_members<E: EntityTrait>(
    db: &DatabaseTransaction,
    table: E,
    columns: [E::Column; 3],
    tenant: Uuid,
    owner: Uuid,
    members: impl IntoIterator<Item = Uuid>,
) -> Result<(), Error> {
    let [tenant_column, owner_column, _] = columns;

    E::delete_many()
        .filter(tenant_column.eq(tenant))
        .filter(owner_column.eq(owner))
        .exec(db)
        .await
        .map_err(plugin_error)?;

    let members: Vec<_> = members.into_iter().collect();

    for chunk in members.chunks(MEMBER_BATCH_SIZE) {
        let mut insert = SqlQuery::insert();

        insert
            .into_table(table)
            .columns(columns)
            .on_conflict(OnConflict::new().do_nothing().to_owned());

        for member in chunk {
            insert
                .values([Expr::val(tenant), Expr::val(owner), Expr::val(*member)])
                .map_err(|error| Error::EngineError(error.into()))?;
        }

        db.execute(&insert).await.map_err(plugin_error)?;
    }

    Ok(())
}

pub(super) async fn update_access_policy(
    db: &DatabaseTransaction,
    tenant: TenantId,
    actor: UserId,
    id: PluginInstanceId,
    policy: PluginPolicy,
) -> Result<PluginInstance, Error> {
    use instance::Column;
    use plugin_group::Column as Group;
    use plugin_user::Column as User;

    let tenant_uuid = Uuid::from(tenant);
    let id_uuid = Uuid::from(id);

    let (mode, users, groups) = match policy {
        PluginPolicy::Public => (Mode::Public, vec![], vec![]),
        PluginPolicy::Inherited => (Mode::Inherited, vec![], vec![]),
        PluginPolicy::Membership { users, groups } => (Mode::Membership, users, groups),
    };

    let result = instance::Entity::update_many()
        .filter(Column::TenantId.eq(tenant_uuid))
        .filter(Column::Id.eq(id_uuid))
        .col_expr(Column::AccessMode, Expr::val(mode))
        .col_expr(Column::UpdatedAt, Expr::val(Utc::now()))
        .col_expr(Column::UpdatedBy, Expr::val(Uuid::from(actor)))
        .exec(db)
        .await
        .map_err(plugin_error)?;

    if result.rows_affected == 0 {
        return Err(Error::NotFound);
    }

    replace_members(
        db,
        plugin_user::Entity,
        [User::TenantId, User::PluginInstanceId, User::UserId],
        tenant_uuid,
        id_uuid,
        users.into_iter().map(Into::into),
    )
    .await?;

    replace_members(
        db,
        plugin_group::Entity,
        [Group::TenantId, Group::PluginInstanceId, Group::GroupId],
        tenant_uuid,
        id_uuid,
        groups.into_iter().map(Into::into),
    )
    .await?;

    get_instance(db, tenant, id).await?.ok_or(Error::NotFound)
}

impl TryFrom<installed_plugin::Model> for InstalledPlugin {
    type Error = anyhow::Error;

    fn try_from(row: installed_plugin::Model) -> anyhow::Result<Self> {
        Ok(Self {
            name: row.name.parse()?,
            version: row.version.parse()?,
            display_name: row.display_name,
            description: row.description,
            config_schema: row.config_schema,
            digest: row.digest.parse()?,
            installed_at: row.installed_at,
            installed_by: row.installed_by.into(),
        })
    }
}

impl TryFrom<default_plugin::Model> for InstalledPlugin {
    type Error = anyhow::Error;

    fn try_from(row: default_plugin::Model) -> anyhow::Result<Self> {
        Ok(Self {
            name: row.name.parse()?,
            version: row.version.parse()?,
            display_name: row.display_name,
            description: row.description,
            config_schema: row.config_schema,
            digest: row.digest.parse()?,
            installed_at: row.synced_at,
            installed_by: Uuid::nil().into(),
        })
    }
}

pub(super) async fn upsert_installed_plugin(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    actor_id: UserId,
    plugin: NewInstalledPlugin,
) -> Result<InstalledPlugin, Error> {
    use installed_plugin::Column;

    let now = Utc::now();

    let model = installed_plugin::Model {
        tenant_id: tenant_id.into(),
        name: plugin.name.to_string(),
        version: plugin.version.to_string(),
        display_name: plugin.display_name,
        description: plugin.description,
        config_schema: plugin.config_schema,
        digest: plugin.digest.to_string(),
        installed_at: now,
        installed_by: actor_id.into(),
    };

    let saved = installed_plugin::Entity::insert(installed_plugin::ActiveModel::from(model))
        .on_conflict(
            OnConflict::columns([Column::TenantId, Column::Name])
                .update_columns([
                    Column::Version,
                    Column::DisplayName,
                    Column::Description,
                    Column::ConfigSchema,
                    Column::Digest,
                    Column::InstalledAt,
                    Column::InstalledBy,
                ])
                .to_owned(),
        )
        .exec_with_returning(db)
        .await
        .map_err(plugin_error)?;

    saved.try_into().map_err(Error::EngineError)
}

pub(super) async fn get_installed_plugin(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    name: &PluginName,
) -> Result<Option<InstalledPlugin>, Error> {
    let tenant_uuid = Uuid::from(tenant_id);
    let key = name.to_string();

    if let Some(row) = installed_plugin::Entity::find_by_id((tenant_uuid, key.clone()))
        .one(db)
        .await
        .map_err(plugin_error)?
    {
        return row.try_into().map(Some).map_err(Error::EngineError);
    }

    if disabled_default_plugin::Entity::find_by_id((tenant_uuid, key.clone()))
        .one(db)
        .await
        .map_err(plugin_error)?
        .is_some()
    {
        return Ok(None);
    }

    let default = default_plugin::Entity::find_by_id(key)
        .one(db)
        .await
        .map_err(plugin_error)?;

    default
        .map(TryInto::try_into)
        .transpose()
        .map_err(Error::EngineError)
}

pub(super) async fn list_installed_plugins(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
) -> Result<Vec<InstalledPlugin>, Error> {
    let tenant_uuid = Uuid::from(tenant_id);

    let default_rows = default_plugin::Entity::find()
        .order_by_asc(default_plugin::Column::Name)
        .all(db)
        .await
        .map_err(plugin_error)?;

    let disabled_rows = disabled_default_plugin::Entity::find()
        .filter(disabled_default_plugin::Column::TenantId.eq(tenant_uuid))
        .all(db)
        .await
        .map_err(plugin_error)?;

    let tenant_rows = installed_plugin::Entity::find()
        .filter(installed_plugin::Column::TenantId.eq(tenant_uuid))
        .order_by_asc(installed_plugin::Column::Name)
        .all(db)
        .await
        .map_err(plugin_error)?;

    let disabled: HashSet<String> = disabled_rows.into_iter().map(|row| row.name).collect();
    let mut merged: BTreeMap<PluginName, InstalledPlugin> = BTreeMap::new();

    for row in default_rows {
        if disabled.contains(&row.name) {
            continue;
        }

        let plugin: InstalledPlugin = row.try_into().map_err(Error::EngineError)?;
        merged.insert(plugin.name.clone(), plugin);
    }

    for row in tenant_rows {
        let plugin: InstalledPlugin = row.try_into().map_err(Error::EngineError)?;
        merged.insert(plugin.name.clone(), plugin);
    }

    Ok(merged.into_values().collect())
}

pub(super) async fn delete_installed_plugin(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    name: &PluginName,
) -> Result<Option<InstalledPlugin>, Error> {
    use installed_plugin::Column;

    let deleted = installed_plugin::Entity::delete_many()
        .filter(Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(Column::Name.eq(name.as_str()))
        .exec_with_returning(db)
        .await
        .map_err(plugin_error)?;

    deleted
        .into_iter()
        .next()
        .map(TryInto::try_into)
        .transpose()
        .map_err(Error::EngineError)
}

pub(super) async fn count_instances_for_plugin(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    name: &PluginName,
) -> Result<u64, Error> {
    use instance::Column;

    instance::Entity::find()
        .filter(Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(Column::Name.eq(name.as_str()))
        .count(db)
        .await
        .map_err(plugin_error)
}

pub(super) async fn count_installed_plugin_digest(
    db: &impl ConnectionTrait,
    digest: &PluginDigest,
) -> Result<u64, Error> {
    let tenant_count = installed_plugin::Entity::find()
        .filter(installed_plugin::Column::Digest.eq(digest.as_str()))
        .count(db)
        .await
        .map_err(plugin_error)?;

    let default_count = default_plugin::Entity::find()
        .filter(default_plugin::Column::Digest.eq(digest.as_str()))
        .count(db)
        .await
        .map_err(plugin_error)?;

    Ok(tenant_count + default_count)
}

pub(super) async fn upsert_default_plugin(
    db: &impl ConnectionTrait,
    plugin: NewInstalledPlugin,
) -> Result<InstalledPlugin, Error> {
    use default_plugin::Column;

    let now = Utc::now();

    let model = default_plugin::Model {
        name: plugin.name.to_string(),
        version: plugin.version.to_string(),
        display_name: plugin.display_name,
        description: plugin.description,
        config_schema: plugin.config_schema,
        digest: plugin.digest.to_string(),
        synced_at: now,
    };

    let saved = default_plugin::Entity::insert(default_plugin::ActiveModel::from(model))
        .on_conflict(
            OnConflict::column(Column::Name)
                .update_columns([
                    Column::Version,
                    Column::DisplayName,
                    Column::Description,
                    Column::ConfigSchema,
                    Column::Digest,
                    Column::SyncedAt,
                ])
                .to_owned(),
        )
        .exec_with_returning(db)
        .await
        .map_err(plugin_error)?;

    saved.try_into().map_err(Error::EngineError)
}

pub(crate) async fn get_default_plugin(
    db: &impl ConnectionTrait,
    name: &PluginName,
) -> Result<Option<InstalledPlugin>, Error> {
    let row = default_plugin::Entity::find_by_id(name.to_string())
        .one(db)
        .await
        .map_err(plugin_error)?;

    row.map(TryInto::try_into)
        .transpose()
        .map_err(Error::EngineError)
}

pub(super) async fn list_default_plugins(
    db: &impl ConnectionTrait,
) -> Result<Vec<InstalledPlugin>, Error> {
    let rows = default_plugin::Entity::find()
        .order_by_asc(default_plugin::Column::Name)
        .all(db)
        .await
        .map_err(plugin_error)?;

    rows.into_iter()
        .map(TryInto::try_into)
        .collect::<anyhow::Result<Vec<_>>>()
        .map_err(Error::EngineError)
}

pub(super) async fn delete_default_plugin(
    db: &impl ConnectionTrait,
    name: &PluginName,
) -> Result<Option<InstalledPlugin>, Error> {
    let deleted = default_plugin::Entity::delete_many()
        .filter(default_plugin::Column::Name.eq(name.as_str()))
        .exec_with_returning(db)
        .await
        .map_err(plugin_error)?;

    deleted
        .into_iter()
        .next()
        .map(TryInto::try_into)
        .transpose()
        .map_err(Error::EngineError)
}

pub(super) async fn disable_default_plugin(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    actor_id: UserId,
    name: &PluginName,
) -> Result<(), Error> {
    let model = disabled_default_plugin::Model {
        tenant_id: tenant_id.into(),
        name: name.to_string(),
        disabled_at: Utc::now(),
        disabled_by: actor_id.into(),
    };

    disabled_default_plugin::Entity::insert(disabled_default_plugin::ActiveModel::from(model))
        .on_conflict_do_nothing()
        .exec(db)
        .await
        .map_err(plugin_error)?;

    Ok(())
}

pub(super) async fn enable_default_plugin(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    name: &PluginName,
) -> Result<(), Error> {
    disabled_default_plugin::Entity::delete_by_id((Uuid::from(tenant_id), name.to_string()))
        .exec(db)
        .await
        .map_err(plugin_error)?;

    Ok(())
}

pub(super) async fn count_unoverridden_instances_for_default_plugin(
    db: &impl ConnectionTrait,
    name: &PluginName,
) -> Result<u64, Error> {
    let has_tenant_override = installed_plugin::Entity::find()
        .select_only()
        .column(installed_plugin::Column::Name)
        .filter(
            Expr::col((installed_plugin::Entity, installed_plugin::Column::TenantId))
                .equals((instance::Entity, instance::Column::TenantId)),
        )
        .filter(
            Expr::col((installed_plugin::Entity, installed_plugin::Column::Name))
                .equals((instance::Entity, instance::Column::Name)),
        )
        .into_query();

    instance::Entity::find()
        .filter(instance::Column::Name.eq(name.as_str()))
        .filter(Expr::exists(has_tenant_override).not())
        .count(db)
        .await
        .map_err(plugin_error)
}

pub(super) async fn touch_plugin_blob(
    db: &impl ConnectionTrait,
    digest: &PluginDigest,
    now: DateTime<Utc>,
) -> Result<(), Error> {
    use plugin_blob::Column;

    let model = plugin_blob::Model {
        digest: digest.to_string(),
        last_referenced_at: now,
    };

    plugin_blob::Entity::insert(plugin_blob::ActiveModel::from(model))
        .on_conflict(
            OnConflict::column(Column::Digest)
                .update_column(Column::LastReferencedAt)
                .to_owned(),
        )
        .exec_without_returning(db)
        .await
        .map_err(plugin_error)?;

    Ok(())
}

pub(super) async fn list_expired_unreferenced_plugin_blobs(
    db: &impl ConnectionTrait,
    cutoff: DateTime<Utc>,
    limit: u64,
) -> Result<Vec<PluginDigest>, Error> {
    let referenced_in_tenants = installed_plugin::Entity::find()
        .select_only()
        .column(installed_plugin::Column::Digest)
        .filter(
            Expr::col((installed_plugin::Entity, installed_plugin::Column::Digest))
                .equals((plugin_blob::Entity, plugin_blob::Column::Digest)),
        )
        .into_query();

    let referenced_in_defaults = default_plugin::Entity::find()
        .select_only()
        .column(default_plugin::Column::Digest)
        .filter(
            Expr::col((default_plugin::Entity, default_plugin::Column::Digest))
                .equals((plugin_blob::Entity, plugin_blob::Column::Digest)),
        )
        .into_query();

    let rows = plugin_blob::Entity::find()
        .filter(plugin_blob::Column::LastReferencedAt.lt(cutoff))
        .filter(Expr::exists(referenced_in_tenants).not())
        .filter(Expr::exists(referenced_in_defaults).not())
        .order_by_asc(plugin_blob::Column::LastReferencedAt)
        .order_by_asc(plugin_blob::Column::Digest)
        .limit(limit)
        .all(db)
        .await
        .map_err(plugin_error)?;

    rows.into_iter()
        .map(|row| PluginDigest::new(row.digest).map_err(anyhow::Error::from))
        .collect::<anyhow::Result<Vec<_>>>()
        .map_err(Error::EngineError)
}

pub(super) async fn lock_expired_unreferenced_plugin_blob(
    tx: &DatabaseTransaction,
    digest: &PluginDigest,
    cutoff: DateTime<Utc>,
) -> Result<bool, Error> {
    let mut query = plugin_blob::Entity::find_by_id(digest.as_str());

    if tx.get_database_backend() == DbBackend::Postgres {
        query = query.lock_exclusive();
    }

    let Some(row) = query.one(tx).await.map_err(plugin_error)? else {
        return Ok(false);
    };

    if row.last_referenced_at >= cutoff {
        return Ok(false);
    }

    let references = count_installed_plugin_digest(tx, digest).await?;

    Ok(references == 0)
}

pub(super) async fn delete_plugin_blob_record(
    db: &impl ConnectionTrait,
    digest: &PluginDigest,
) -> Result<(), Error> {
    plugin_blob::Entity::delete_by_id(digest.as_str())
        .exec(db)
        .await
        .map_err(plugin_error)?;

    Ok(())
}

pub(super) async fn get_root_plugin_instance(
    tx: &DatabaseTransaction,
    tenant_id: TenantId,
) -> Result<PluginInstanceId, Error> {
    let mut tenant_query = tenant::Entity::find_by_id(Uuid::from(tenant_id));

    if tx.get_database_backend() == DbBackend::Postgres {
        tenant_query = tenant_query.lock_exclusive();
    }

    if tenant_query.one(tx).await.map_err(plugin_error)?.is_none() {
        return Err(Error::NotFound);
    }

    let root = tenant_root_plugin::Entity::find_by_id(Uuid::from(tenant_id))
        .one(tx)
        .await
        .map_err(plugin_error)?
        .ok_or_else(|| {
            Error::EngineError(anyhow::anyhow!("tenant missing root plugin instance"))
        })?;

    Ok(root.plugin_instance_id.into())
}

pub(crate) async fn set_root_plugin_instance(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    root_plugin_instance: PluginInstanceId,
) -> Result<(), Error> {
    let link = tenant_root_plugin::Model {
        tenant_id: tenant_id.into(),
        plugin_instance_id: root_plugin_instance.into(),
    };

    tenant_root_plugin::Entity::insert(tenant_root_plugin::ActiveModel::from(link))
        .on_conflict(
            OnConflict::column(tenant_root_plugin::Column::TenantId)
                .update_column(tenant_root_plugin::Column::PluginInstanceId)
                .to_owned(),
        )
        .exec_without_returning(db)
        .await
        .map_err(plugin_error)?;

    Ok(())
}
