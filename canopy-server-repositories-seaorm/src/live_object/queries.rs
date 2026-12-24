//! SeaORM query functions for LiveObject metadata, updates, and snapshots.

use std::num::NonZeroU16;

use canopy_server_repositories::live_object::{
    LiveObjectCursor, LiveObjectId, LiveObjectKind, LiveObjectName, LiveObjectPage,
    LiveObjectQuery, LiveObjectRecord, LiveObjectRepositoryError as Error, LiveObjectSnapshot,
    LiveObjectState, LiveObjectUpdateRecord, NewLiveObject, NewNamedLiveObject, PluginInstanceId,
    TenantId, UserId,
};
use chrono::Utc;
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
    TryInsertResult,
    sea_query::{Expr, ExprTrait, OnConflict},
};
use uuid::Uuid;

use crate::{
    entities::{
        live_object as obj, live_object_snapshot as snapshot, live_object_update as update,
    },
    error::live_object_error,
};

impl TryFrom<obj::Model> for LiveObjectRecord {
    type Error = Error;

    fn try_from(row: obj::Model) -> Result<Self, Self::Error> {
        let name = row
            .name
            .map(LiveObjectName::new)
            .transpose()
            .map_err(|error| Error::EngineError(error.into()))?;

        let kind =
            LiveObjectKind::new(row.kind).map_err(|error| Error::EngineError(error.into()))?;

        let snapshot_seq =
            u64::try_from(row.snapshot_seq).map_err(|error| Error::EngineError(error.into()))?;

        let latest_seq =
            u64::try_from(row.latest_seq).map_err(|error| Error::EngineError(error.into()))?;

        let byte_size =
            u64::try_from(row.byte_size).map_err(|error| Error::EngineError(error.into()))?;

        Ok(Self {
            id: LiveObjectId::from(row.id),
            plugin_instance_id: PluginInstanceId::from(row.plugin_instance_id),
            name,
            kind,
            snapshot_seq,
            latest_seq,
            byte_size,
            created_at: row.created_at,
            updated_at: row.updated_at,
            created_by: UserId::from(row.created_by),
            updated_by: UserId::from(row.updated_by),
        })
    }
}

impl TryFrom<snapshot::Model> for LiveObjectSnapshot {
    type Error = Error;

    fn try_from(row: snapshot::Model) -> Result<Self, Self::Error> {
        let snapshot_seq =
            u64::try_from(row.snapshot_seq).map_err(|error| Error::EngineError(error.into()))?;

        Ok(Self {
            snapshot_seq,
            snapshot_bytes: row.snapshot_bytes,
        })
    }
}

impl TryFrom<update::Model> for LiveObjectUpdateRecord {
    type Error = Error;

    fn try_from(row: update::Model) -> Result<Self, Self::Error> {
        let seq = u64::try_from(row.seq).map_err(|error| Error::EngineError(error.into()))?;

        Ok(Self {
            seq,
            author_id: UserId::from(row.author_id),
            update_bytes: row.update_bytes,
            created_at: row.created_at,
        })
    }
}

async fn insert_initial_seed(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: LiveObjectId,
    actor_id: UserId,
    now: chrono::DateTime<Utc>,
    initial_bytes: Vec<u8>,
) -> Result<(), Error> {
    let model = update::Model {
        tenant_id: tenant_id.into(),
        live_object_id: id.into(),
        seq: 1,
        author_id: actor_id.into(),
        update_bytes: initial_bytes,
        created_at: now,
    };

    update::Entity::insert(update::ActiveModel::from(model))
        .exec(db)
        .await
        .map_err(live_object_error)?;

    Ok(())
}

pub(crate) async fn create(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    actor_id: UserId,
    new: NewLiveObject,
) -> Result<LiveObjectRecord, Error> {
    let now = Utc::now();
    let id = LiveObjectId::from(Uuid::new_v4());
    let name = new.name.map(String::from);
    let initial_bytes = new.initial_bytes.filter(|bytes| !bytes.is_empty());
    let latest_seq = if initial_bytes.is_some() { 1 } else { 0 };

    let byte_size = initial_bytes
        .as_ref()
        .map(|bytes| i64::try_from(bytes.len()).unwrap_or(i64::MAX))
        .unwrap_or(0);

    let model = obj::Model {
        tenant_id: tenant_id.into(),
        id: id.into(),
        plugin_instance_id: new.plugin_instance_id.into(),
        name,
        kind: new.kind.as_str().to_owned(),
        snapshot_seq: 0,
        latest_seq,
        byte_size,
        created_at: now,
        updated_at: now,
        created_by: actor_id.into(),
        updated_by: actor_id.into(),
    };

    let row = obj::Entity::insert(obj::ActiveModel::from(model))
        .exec_with_returning(db)
        .await
        .map_err(live_object_error)?;

    if let Some(bytes) = initial_bytes {
        insert_initial_seed(db, tenant_id, id, actor_id, now, bytes).await?;
    }

    LiveObjectRecord::try_from(row)
}

pub(crate) async fn get_or_create(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    actor_id: UserId,
    new: NewNamedLiveObject,
) -> Result<(LiveObjectRecord, bool), Error> {
    let now = Utc::now();
    let id = LiveObjectId::from(Uuid::new_v4());
    let name = new.name;
    let initial_bytes = new.initial_bytes.filter(|bytes| !bytes.is_empty());
    let latest_seq = if initial_bytes.is_some() { 1 } else { 0 };

    let byte_size = initial_bytes
        .as_ref()
        .map(|bytes| i64::try_from(bytes.len()).unwrap_or(i64::MAX))
        .unwrap_or(0);

    let model = obj::Model {
        tenant_id: tenant_id.into(),
        id: id.into(),
        plugin_instance_id: new.plugin_instance_id.into(),
        name: Some(name.as_str().to_owned()),
        kind: new.kind.as_str().to_owned(),
        snapshot_seq: 0,
        latest_seq,
        byte_size,
        created_at: now,
        updated_at: now,
        created_by: actor_id.into(),
        updated_by: actor_id.into(),
    };

    let inserted = obj::Entity::insert(obj::ActiveModel::from(model))
        .on_conflict_do_nothing_on([
            obj::Column::TenantId,
            obj::Column::PluginInstanceId,
            obj::Column::Name,
        ])
        .exec(db)
        .await
        .map_err(live_object_error)?;

    match inserted {
        TryInsertResult::Inserted(_) => {
            if let Some(bytes) = initial_bytes {
                insert_initial_seed(db, tenant_id, id, actor_id, now, bytes).await?;
            }

            let created = get(db, tenant_id, id).await?.ok_or(Error::NotFound)?;

            Ok((created, true))
        }
        TryInsertResult::Conflicted | TryInsertResult::Empty => {
            let existing = get_by_name(db, tenant_id, new.plugin_instance_id, &name)
                .await?
                .ok_or(Error::NotFound)?;

            Ok((existing, false))
        }
    }
}

pub(crate) async fn get(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: LiveObjectId,
) -> Result<Option<LiveObjectRecord>, Error> {
    let row = obj::Entity::find_by_id((Uuid::from(tenant_id), Uuid::from(id)))
        .one(db)
        .await
        .map_err(live_object_error)?;

    row.map(LiveObjectRecord::try_from).transpose()
}

pub(crate) async fn get_by_name(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    instance_id: PluginInstanceId,
    name: &LiveObjectName,
) -> Result<Option<LiveObjectRecord>, Error> {
    let row = obj::Entity::find()
        .filter(obj::Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(obj::Column::PluginInstanceId.eq(Uuid::from(instance_id)))
        .filter(obj::Column::Name.eq(name.as_str()))
        .one(db)
        .await
        .map_err(live_object_error)?;

    row.map(LiveObjectRecord::try_from).transpose()
}

pub(crate) async fn list(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    instance_id: PluginInstanceId,
    query: LiveObjectQuery,
    max_page_size: NonZeroU16,
) -> Result<LiveObjectPage, Error> {
    if query.limit > max_page_size {
        return Err(Error::InvalidRequest(anyhow::anyhow!(
            "page limit {} exceeds configured maximum of {}",
            query.limit,
            max_page_size,
        )));
    }

    let limit = query.limit.get();

    let mut select = obj::Entity::find()
        .filter(obj::Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(obj::Column::PluginInstanceId.eq(Uuid::from(instance_id)));

    if let Some(kind) = query.kind {
        select = select.filter(obj::Column::Kind.eq(kind.as_str()));
    }

    if let Some(cursor) = query.after {
        select = select.filter(
            Condition::any()
                .add(obj::Column::CreatedAt.gt(cursor.created_at))
                .add(
                    Condition::all()
                        .add(obj::Column::CreatedAt.eq(cursor.created_at))
                        .add(obj::Column::Id.gt(Uuid::from(cursor.id))),
                ),
        );
    }

    let mut rows = select
        .order_by_asc(obj::Column::CreatedAt)
        .order_by_asc(obj::Column::Id)
        .limit(u64::from(limit) + 1)
        .all(db)
        .await
        .map_err(live_object_error)?;

    let has_more = rows.len() > usize::from(limit);

    if has_more {
        rows.truncate(usize::from(limit));
    }

    let objects = rows
        .into_iter()
        .map(LiveObjectRecord::try_from)
        .collect::<Result<Vec<_>, _>>()?;

    let next = has_more
        .then(|| objects.last().map(LiveObjectCursor::from))
        .flatten();

    Ok(LiveObjectPage { objects, next })
}

pub(crate) async fn delete(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: LiveObjectId,
) -> Result<Option<LiveObjectRecord>, Error> {
    let Some(existing) = get(db, tenant_id, id).await? else {
        return Ok(None);
    };

    obj::Entity::delete_by_id((Uuid::from(tenant_id), Uuid::from(id)))
        .exec(db)
        .await
        .map_err(live_object_error)?;

    Ok(Some(existing))
}

pub(crate) async fn load_updates_after(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: LiveObjectId,
    after_seq: u64,
) -> Result<Vec<LiveObjectUpdateRecord>, Error> {
    let after = i64::try_from(after_seq).map_err(|error| Error::InvalidRequest(error.into()))?;

    let rows = update::Entity::find()
        .filter(update::Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(update::Column::LiveObjectId.eq(Uuid::from(id)))
        .filter(update::Column::Seq.gt(after))
        .order_by_asc(update::Column::Seq)
        .all(db)
        .await
        .map_err(live_object_error)?;

    rows.into_iter()
        .map(LiveObjectUpdateRecord::try_from)
        .collect()
}

pub(crate) async fn load_state(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: LiveObjectId,
) -> Result<Option<LiveObjectState>, Error> {
    let Some(record) = get(db, tenant_id, id).await? else {
        return Ok(None);
    };

    let snap = snapshot::Entity::find_by_id((Uuid::from(tenant_id), Uuid::from(id)))
        .one(db)
        .await
        .map_err(live_object_error)?;

    let snapshot = snap.map(LiveObjectSnapshot::try_from).transpose()?;
    let after_seq = snapshot.as_ref().map(|s| s.snapshot_seq).unwrap_or(0);
    let updates = load_updates_after(db, tenant_id, id, after_seq).await?;

    Ok(Some(LiveObjectState {
        record,
        snapshot,
        updates,
    }))
}

pub(crate) async fn append_update(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: LiveObjectId,
    author_id: UserId,
    update_bytes: Vec<u8>,
) -> Result<LiveObjectUpdateRecord, Error> {
    let now = Utc::now();

    let added_bytes =
        i64::try_from(update_bytes.len()).map_err(|error| Error::InvalidRequest(error.into()))?;

    let updated = obj::Entity::update_many()
        .col_expr(
            obj::Column::LatestSeq,
            Expr::col(obj::Column::LatestSeq).add(1),
        )
        .col_expr(
            obj::Column::ByteSize,
            Expr::col(obj::Column::ByteSize).add(added_bytes),
        )
        .col_expr(obj::Column::UpdatedAt, Expr::val(now).into())
        .col_expr(
            obj::Column::UpdatedBy,
            Expr::val(Uuid::from(author_id)).into(),
        )
        .filter(obj::Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(obj::Column::Id.eq(Uuid::from(id)))
        .exec_with_returning(db)
        .await
        .map_err(live_object_error)?;

    let row = updated.into_iter().next().ok_or(Error::NotFound)?;
    let seq = u64::try_from(row.latest_seq).map_err(|error| Error::EngineError(error.into()))?;

    let model = update::Model {
        tenant_id: tenant_id.into(),
        live_object_id: id.into(),
        seq: row.latest_seq,
        author_id: author_id.into(),
        update_bytes: update_bytes.clone(),
        created_at: now,
    };

    update::Entity::insert(update::ActiveModel::from(model))
        .exec(db)
        .await
        .map_err(live_object_error)?;

    Ok(LiveObjectUpdateRecord {
        seq,
        author_id,
        update_bytes,
        created_at: now,
    })
}

pub(crate) async fn compact(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: LiveObjectId,
    target_seq: u64,
    snapshot_bytes: Vec<u8>,
) -> Result<Option<u64>, Error> {
    let target = i64::try_from(target_seq).map_err(|error| Error::InvalidRequest(error.into()))?;

    let snapshot_len =
        i64::try_from(snapshot_bytes.len()).map_err(|error| Error::InvalidRequest(error.into()))?;

    let now = Utc::now();

    let claimed = obj::Entity::update_many()
        .col_expr(obj::Column::SnapshotSeq, Expr::val(target).into())
        .filter(obj::Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(obj::Column::Id.eq(Uuid::from(id)))
        .filter(obj::Column::SnapshotSeq.lt(target))
        .filter(obj::Column::LatestSeq.gte(target))
        .exec(db)
        .await
        .map_err(live_object_error)?;

    if claimed.rows_affected == 0 {
        let row = obj::Entity::find_by_id((Uuid::from(tenant_id), Uuid::from(id)))
            .one(db)
            .await
            .map_err(live_object_error)?
            .ok_or(Error::NotFound)?;

        if target <= row.snapshot_seq {
            return Ok(None);
        }

        return Err(Error::InvalidRequest(anyhow::anyhow!(
            "compaction target_seq {target_seq} exceeds latest_seq {}",
            row.latest_seq,
        )));
    }

    let snapshot_model = snapshot::Model {
        tenant_id: tenant_id.into(),
        live_object_id: id.into(),
        snapshot_seq: target,
        snapshot_bytes,
        updated_at: now,
    };

    snapshot::Entity::insert(snapshot::ActiveModel::from(snapshot_model))
        .on_conflict(
            OnConflict::columns([snapshot::Column::TenantId, snapshot::Column::LiveObjectId])
                .update_columns([
                    snapshot::Column::SnapshotSeq,
                    snapshot::Column::SnapshotBytes,
                    snapshot::Column::UpdatedAt,
                ])
                .to_owned(),
        )
        .exec(db)
        .await
        .map_err(live_object_error)?;

    update::Entity::delete_many()
        .filter(update::Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(update::Column::LiveObjectId.eq(Uuid::from(id)))
        .filter(update::Column::Seq.lte(target))
        .exec(db)
        .await
        .map_err(live_object_error)?;

    let remaining_bytes: i64 = update::Entity::find()
        .select_only()
        .column_as(
            Expr::cust("CAST(COALESCE(SUM(LENGTH(update_bytes)), 0) AS BIGINT)"),
            "remaining_bytes",
        )
        .filter(update::Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(update::Column::LiveObjectId.eq(Uuid::from(id)))
        .into_tuple::<i64>()
        .one(db)
        .await
        .map_err(live_object_error)?
        .unwrap_or(0);

    let total_bytes = snapshot_len.saturating_add(remaining_bytes);

    obj::Entity::update_many()
        .col_expr(obj::Column::ByteSize, Expr::val(total_bytes).into())
        .filter(obj::Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(obj::Column::Id.eq(Uuid::from(id)))
        .exec(db)
        .await
        .map_err(live_object_error)?;

    let total_bytes_u64 =
        u64::try_from(total_bytes).map_err(|error| Error::EngineError(error.into()))?;

    Ok(Some(total_bytes_u64))
}
