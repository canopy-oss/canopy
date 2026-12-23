use std::num::NonZeroU16;

use canopy_server_repositories::{
    plugin::{
        AccessMode, AccessScope, ChildPage, ChildQuery, CollectionKey, CompositeKey, Direction,
        InstanceAccess, JsonObject, NewPluginInstance, Object, ObjectPage, PluginIdentity,
        PluginInstance, PluginInstanceId, PluginPolicy, PluginRepositoryError as Error, Put, Query,
        RangeKey, merge_patch,
    },
    tenant::TenantId,
    users::UserId,
};
use chrono::Utc;
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseTransaction, EntityTrait, FromQueryResult,
    QueryFilter, QueryOrder, QuerySelect, QueryTrait, Select, Set, Statement,
    sea_query::{Expr, ExprTrait, OnConflict, Order, Query as SqlQuery},
};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    entities::{
        plugin_group,
        plugin_instance::{self as instance, AccessMode as Mode},
        plugin_object as object, plugin_user, user, user_group_member,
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
            identity: PluginIdentity {
                name: row.name.parse()?,
                version: row.version.parse()?,
            },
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

pub(super) async fn create_instance(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    actor_id: UserId,
    new: NewPluginInstance,
) -> Result<PluginInstance, Error> {
    let now = Utc::now();

    let model = instance::Model {
        tenant_id: tenant_id.into(),
        id: Uuid::new_v4(),
        name: new.plugin.name.to_string(),
        version: new.plugin.version.to_string(),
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
        query = query
            .filter(Column::Name.eq(plugin.name.to_string()))
            .filter(Column::Version.eq(plugin.version.to_string()));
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
