//! Backend-independent contract checks for `PluginRepository` object operations.

pub mod suite;

use canopy_server_repositories::{
    plugin::{
        CollectionKey, CompositeKey, Direction, JsonObject, NewPluginInstance, Object,
        PluginInstanceId, PluginRepository, Put, Query, RangeFilter, RangeKey,
    },
    tenant::{NewTenant, Tenant, TenantId, TenantRepository, TenantRepositoryError},
    users::UserId,
};
use canopy_server_repositories_seaorm::{
    SeaOrmTenantRepository,
    entities::{plugin_instance, tenant, user},
};
use sea_orm::{DatabaseConnection, EntityTrait};
use serde_json::json;
use uuid::Uuid;

/// A fresh random collection key.
pub fn collection_key() -> CollectionKey {
    CollectionKey::new(format!("collection-{}", Uuid::new_v4())).unwrap()
}

/// A fresh random range key.
pub fn range_key() -> RangeKey {
    RangeKey::new(format!("range-{}", Uuid::new_v4())).unwrap()
}

pub fn composite_key(collection_key: CollectionKey, range_key: Option<RangeKey>) -> CompositeKey {
    CompositeKey {
        collection_key,
        range_key,
    }
}

/// An ascending query over all matching keys.
pub fn query(collection_key: CollectionKey, range: Option<RangeFilter>) -> Query {
    Query {
        collection_key,
        range,
        after: None,
        limit: std::num::NonZeroU16::new(100).unwrap(),
        direction: Direction::Asc,
    }
}

fn sample_value() -> serde_json::Value {
    json!({
        "text": "hello 🌳",
        "nested": {"enabled": true},
        "items": [1, null, "two"]
    })
}

pub fn assert_object(actual: &Object, expected: &Object) {
    assert_eq!(
        actual.key.collection_key, expected.key.collection_key,
        "collection key mismatch"
    );

    assert_eq!(
        actual.key.range_key, expected.key.range_key,
        "range key mismatch"
    );

    assert_eq!(actual.revision, expected.revision, "revision mismatch");

    assert_eq!(
        actual.created_at, expected.created_at,
        "created_at mismatch"
    );

    assert_eq!(
        actual.updated_at, expected.updated_at,
        "updated_at mismatch"
    );

    assert_eq!(actual.value, expected.value, "value mismatch");
    assert_eq!(actual.created_by, expected.created_by);
    assert_eq!(actual.updated_by, expected.updated_by);
}

fn range_strings(objects: &[Object]) -> Vec<String> {
    objects
        .iter()
        .filter_map(|o| o.key.range_key.as_ref().map(|k| k.to_string()))
        .collect()
}

/// `put` supplies identity (revision, timestamps) on top of the caller's key
/// and value, and `get` round-trips the stored object.
pub async fn put_and_get<R: PluginRepository>(
    repo: &R,
    tenant_id: TenantId,
    instance_id: PluginInstanceId,
) {
    let key = composite_key(collection_key(), Some(range_key()));
    let value = sample_value();

    let stored = repo
        .put_object(
            tenant_id,
            instance_id,
            actor(),
            Put {
                key: key.clone(),
                value: value.clone(),
            },
        )
        .await
        .unwrap();

    assert_eq!(stored.key.collection_key, key.collection_key);
    assert_eq!(stored.key.range_key, key.range_key);
    assert_eq!(stored.revision, 1, "a fresh object starts at revision 1");
    assert_eq!(stored.value, value);

    let updated_at = stored
        .updated_at
        .expect("a fresh object must carry an updated_at");

    assert!(updated_at >= stored.created_at);

    let fetched = repo
        .get_object(tenant_id, instance_id, key.clone())
        .await
        .unwrap()
        .expect("the object must exist after put");

    assert_object(&fetched, &stored);

    assert!(
        repo.get_object(
            tenant_id,
            instance_id,
            composite_key(collection_key(), Some(range_key()))
        )
        .await
        .unwrap()
        .is_none()
    );
}

/// `put` upserts an existing key, incrementing its revision while preserving
/// `created_at`.
pub async fn put_updates_existing<R: PluginRepository>(
    repo: &R,
    tenant_id: TenantId,
    instance_id: PluginInstanceId,
) {
    let key = composite_key(collection_key(), Some(range_key()));

    let stored = repo
        .put_object(
            tenant_id,
            instance_id,
            actor(),
            Put {
                key: key.clone(),
                value: sample_value(),
            },
        )
        .await
        .unwrap();

    let updated = repo
        .put_object(
            tenant_id,
            instance_id,
            actor(),
            Put {
                key: key.clone(),
                value: json!({"replacement": true}),
            },
        )
        .await
        .unwrap();

    assert_eq!(updated.revision, stored.revision + 1);
    assert_eq!(updated.created_at, stored.created_at);
    assert_eq!(updated.value, json!({"replacement": true}));

    let current = repo
        .get_object(tenant_id, instance_id, key)
        .await
        .unwrap()
        .expect("the updated object must exist");

    assert_object(&current, &updated);
}

/// A query returns every object in the collection, in range-key order, and
/// never leaks objects from other collections.
pub async fn query_collection<R: PluginRepository>(
    repo: &R,
    tenant_id: TenantId,
    instance_id: PluginInstanceId,
) {
    let collection = collection_key();
    let mut expected = Vec::new();

    expected.push(
        repo.put_object(
            tenant_id,
            instance_id,
            actor(),
            Put {
                key: composite_key(collection.clone(), None),
                value: json!({"index": 0}),
            },
        )
        .await
        .unwrap(),
    );

    for (index, range) in ["alpha", "beta", "gamma"].iter().enumerate() {
        expected.push(
            repo.put_object(
                tenant_id,
                instance_id,
                actor(),
                Put {
                    key: composite_key(collection.clone(), Some(RangeKey::new(*range).unwrap())),
                    value: json!({"index": index + 1}),
                },
            )
            .await
            .unwrap(),
        );
    }

    let actual = repo
        .query_objects(tenant_id, instance_id, query(collection, None))
        .await
        .unwrap()
        .objects;

    assert_eq!(
        actual.len(),
        expected.len(),
        "query must return the whole collection"
    );

    for expected in &expected {
        let actual = actual
            .iter()
            .find(|o| o.key.range_key == expected.key.range_key)
            .unwrap_or_else(|| panic!("query must return every object in the collection"));

        assert_object(actual, expected);
    }

    assert_eq!(
        range_strings(&actual),
        vec!["alpha".to_string(), "beta".to_string(), "gamma".to_string()]
    );

    assert!(
        repo.query_objects(tenant_id, instance_id, query(collection_key(), None))
            .await
            .unwrap()
            .objects
            .is_empty()
    );
}

/// Range filters include the start and exclude the end.
pub async fn query_range_filter<R: PluginRepository>(
    repo: &R,
    tenant_id: TenantId,
    instance_id: PluginInstanceId,
) {
    let collection = collection_key();

    for range in ["a", "b", "c", "d"] {
        repo.put_object(
            tenant_id,
            instance_id,
            actor(),
            Put {
                key: composite_key(collection.clone(), Some(RangeKey::new(range).unwrap())),
                value: json!(range),
            },
        )
        .await
        .unwrap();
    }

    let actual = repo
        .query_objects(
            tenant_id,
            instance_id,
            query(
                collection.clone(),
                Some(RangeFilter {
                    start: Some(RangeKey::new("b").unwrap()),
                    end: Some(RangeKey::new("d").unwrap()),
                }),
            ),
        )
        .await
        .unwrap()
        .objects;

    assert_eq!(
        range_strings(&actual),
        vec!["b".to_string(), "c".to_string()]
    );

    let actual = repo
        .query_objects(
            tenant_id,
            instance_id,
            query(
                collection.clone(),
                Some(RangeFilter {
                    start: None,
                    end: Some(RangeKey::new("c").unwrap()),
                }),
            ),
        )
        .await
        .unwrap()
        .objects;

    assert_eq!(
        range_strings(&actual),
        vec!["a".to_string(), "b".to_string()]
    );

    let actual = repo
        .query_objects(
            tenant_id,
            instance_id,
            query(
                collection.clone(),
                Some(RangeFilter {
                    start: Some(RangeKey::new("c").unwrap()),
                    end: None,
                }),
            ),
        )
        .await
        .unwrap()
        .objects;

    assert_eq!(
        range_strings(&actual),
        vec!["c".to_string(), "d".to_string()]
    );

    let actual = repo
        .query_objects(
            tenant_id,
            instance_id,
            query(
                collection,
                Some(RangeFilter {
                    start: Some(RangeKey::new("e").unwrap()),
                    end: None,
                }),
            ),
        )
        .await
        .unwrap()
        .objects;

    assert!(actual.is_empty());
}

/// `delete` returns the removed object and the key resolves to None from then
/// on. Deleting a missing key returns None.
pub async fn delete<R: PluginRepository>(
    repo: &R,
    tenant_id: TenantId,
    instance_id: PluginInstanceId,
) {
    let key = composite_key(collection_key(), Some(range_key()));

    let stored = repo
        .put_object(
            tenant_id,
            instance_id,
            actor(),
            Put {
                key: key.clone(),
                value: sample_value(),
            },
        )
        .await
        .unwrap();

    let deleted = repo
        .delete_object(tenant_id, instance_id, key.clone())
        .await
        .unwrap()
        .expect("delete must return the removed object");

    assert_object(&deleted, &stored);

    assert!(
        repo.get_object(tenant_id, instance_id, key.clone())
            .await
            .unwrap()
            .is_none()
    );

    assert!(
        repo.delete_object(tenant_id, instance_id, key)
            .await
            .unwrap()
            .is_none(),
        "deleting a missing key must resolve to None"
    );
}

/// Reads, writes and deletes are scoped to a tenant.
pub async fn tenant_isolation<R: PluginRepository>(
    repo: &R,
    tenant_id: TenantId,
    other_tenant_id: TenantId,
    instance_id: PluginInstanceId,
) {
    let collection = collection_key();
    let key = composite_key(collection.clone(), Some(range_key()));

    let other = repo
        .put_object(
            other_tenant_id,
            instance_id,
            actor(),
            Put {
                key: key.clone(),
                value: json!({"tenant": "other"}),
            },
        )
        .await
        .unwrap();

    assert!(
        repo.get_object(tenant_id, instance_id, key.clone())
            .await
            .unwrap()
            .is_none()
    );

    assert!(
        repo.query_objects(tenant_id, instance_id, query(collection.clone(), None))
            .await
            .unwrap()
            .objects
            .is_empty()
    );

    assert!(
        repo.delete_object(tenant_id, instance_id, key.clone())
            .await
            .unwrap()
            .is_none()
    );

    let stored = repo
        .put_object(
            tenant_id,
            instance_id,
            actor(),
            Put {
                key: key.clone(),
                value: json!({"tenant": "primary"}),
            },
        )
        .await
        .unwrap();

    for (tenant, expected) in [(tenant_id, &stored), (other_tenant_id, &other)] {
        let fetched = repo
            .get_object(tenant, instance_id, key.clone())
            .await
            .unwrap()
            .unwrap();

        assert_object(&fetched, expected);

        let results = repo
            .query_objects(tenant, instance_id, query(collection.clone(), None))
            .await
            .unwrap()
            .objects;

        assert_eq!(results.len(), 1);
        assert_object(&results[0], expected);
    }

    let deleted = repo
        .delete_object(other_tenant_id, instance_id, key.clone())
        .await
        .unwrap()
        .unwrap();

    assert_object(&deleted, &other);

    assert!(
        repo.get_object(other_tenant_id, instance_id, key.clone())
            .await
            .unwrap()
            .is_none()
    );

    let deleted = repo
        .delete_object(tenant_id, instance_id, key)
        .await
        .unwrap()
        .unwrap();

    assert_object(&deleted, &stored);
}

pub fn actor() -> UserId {
    Uuid::from_u128(5).into()
}

pub async fn create_tenant(
    tenants: &SeaOrmTenantRepository,
    new_tenant: NewTenant,
) -> Result<Tenant, TenantRepositoryError> {
    let mut tx = tenants.begin_create(new_tenant).await?;

    tx.set_root_plugin_instance(
        Uuid::nil().into(),
        NewPluginInstance {
            plugin: "@test/root".parse().unwrap(),
            parent: None,
            config: JsonObject::new(),
            metadata: JsonObject::new(),
        },
    )
    .await?;

    tx.commit().await
}

pub async fn seed_tenant(db: &DatabaseConnection, tenant_id: TenantId) {
    let now = chrono::Utc::now();

    let tenant = tenant::Model {
        id: tenant_id.into(),
        slug: format!("test-{tenant_id}"),
        auth_config: json!("Disabled"),
    };

    tenant::Entity::insert(tenant::ActiveModel::from(tenant))
        .on_conflict_do_nothing()
        .exec(db)
        .await
        .unwrap();

    let actor = user::Model {
        tenant_id: tenant_id.into(),
        id: actor().into(),
        kind: user::Kind::Human,
        status: user::Status::Inactive,
        role: user::Role::Member,
        revision: 1,
        display_name: "Test actor".into(),
        email: Some("actor@example.test".into()),
        email_key: Some("actor@example.test".into()),
        email_verified: false,
        description: None,
        system_prompt: None,
        agent_transport: None,
        created_by: None,
        created_at: now,
        profile_synced_at: now,
    };

    user::Entity::insert(user::ActiveModel::from(actor))
        .on_conflict_do_nothing()
        .exec(db)
        .await
        .unwrap();
}

pub async fn seed_instance(
    db: &DatabaseConnection,
    tenant_id: TenantId,
    instance_id: PluginInstanceId,
) {
    seed_tenant(db, tenant_id).await;

    let now = chrono::Utc::now();

    let instance = plugin_instance::Model {
        access_mode: plugin_instance::AccessMode::Public,
        tenant_id: tenant_id.into(),
        id: instance_id.into(),
        name: "@example/plugin".into(),
        config: json!({}),
        metadata: json!({}),
        parent_id: None,
        created_at: now,
        updated_at: now,
        created_by: actor().into(),
        updated_by: actor().into(),
    };

    plugin_instance::Entity::insert(plugin_instance::ActiveModel::from(instance))
        .on_conflict_do_nothing()
        .exec(db)
        .await
        .unwrap();
}

pub async fn concurrent_upserts(
    repo: &impl PluginRepository,
    tenant_id: TenantId,
    instance_id: PluginInstanceId,
) {
    let key = CompositeKey::new(collection_key(), None);

    let write = |value| {
        repo.put_object(
            tenant_id,
            instance_id,
            actor(),
            Put {
                key: key.clone(),
                value: json!(value),
            },
        )
    };

    let (first, second) = tokio::join!(write(1), write(2));
    let mut rows = [first.unwrap(), second.unwrap()];

    rows.sort_by_key(|row| row.revision);

    assert_eq!(rows[0].revision, 1);
    assert_eq!(rows[1].revision, 2);
    assert_eq!(rows[0].created_at, rows[1].created_at);

    let saved = repo
        .get_object(tenant_id, instance_id, key)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(saved, rows[1]);
}

pub async fn unicode_range_order(
    repo: &impl PluginRepository,
    tenant_id: TenantId,
    instance_id: PluginInstanceId,
) {
    let collection = collection_key();

    for key in ["é", "z", "🌳", "e\u{301}", "Z"] {
        let put = Put {
            key: CompositeKey::new(collection.clone(), Some(RangeKey::new(key).unwrap())),
            value: json!(key),
        };

        repo.put_object(tenant_id, instance_id, actor(), put)
            .await
            .unwrap();
    }

    let mut request = query(collection, None);
    request.direction = Direction::Desc;
    request.limit = std::num::NonZeroU16::new(4).unwrap();

    let rows = repo
        .query_objects(tenant_id, instance_id, request)
        .await
        .unwrap()
        .objects;

    let values: Vec<_> = rows.into_iter().map(|row| row.value).collect();

    assert_eq!(values, ["🌳", "é", "z", "e\u{301}"]);
}

pub async fn object_pages(
    repo: &impl PluginRepository,
    tenant: TenantId,
    instance: PluginInstanceId,
) {
    let collection = collection_key();

    for range in [None, Some("a"), Some("b"), Some("c"), Some("d"), Some("é")] {
        let key = CompositeKey::new(collection.clone(), range.map(|key| key.parse().unwrap()));

        let put = Put {
            key,
            value: json!(range),
        };

        repo.put_object(tenant, instance, actor(), put)
            .await
            .unwrap();
    }

    for direction in [Direction::Asc, Direction::Desc] {
        let bounds = RangeFilter {
            start: Some("b".parse().unwrap()),
            end: Some("é".parse().unwrap()),
        };

        for (range, size, mut expected) in [
            (
                None,
                1,
                vec![None, Some("a"), Some("b"), Some("c"), Some("d"), Some("é")],
            ),
            (Some(bounds), 2, vec![Some("b"), Some("c"), Some("d")]),
        ] {
            if direction == Direction::Desc {
                expected.reverse();
            }

            let mut request = query(collection.clone(), range);
            request.direction = direction;
            request.limit = std::num::NonZeroU16::new(size).unwrap();

            for chunk in expected.chunks(usize::from(size)) {
                let page = repo
                    .query_objects(tenant, instance, request.clone())
                    .await
                    .unwrap();

                let keys: Vec<_> = page
                    .objects
                    .iter()
                    .map(|row| row.key.range_key.as_ref().map(RangeKey::as_str))
                    .collect();

                assert_eq!(keys, chunk);

                let last = *chunk.last().unwrap();

                assert_eq!(page.next.is_none(), Some(&last) == expected.last());

                if let Some(cursor) = &page.next {
                    assert_eq!(cursor.range_key.as_ref().map(RangeKey::as_str), last);
                }

                request.after = page.next;
            }
        }
    }

    let mut request = query(collection, None);
    request.limit = std::num::NonZeroU16::new(2).unwrap();

    let first = repo
        .query_objects(tenant, instance, request.clone())
        .await
        .unwrap();

    repo.delete_object(tenant, instance, first.objects[1].key.clone())
        .await
        .unwrap();

    request.after = first.next;

    let second = repo.query_objects(tenant, instance, request).await.unwrap();

    assert_eq!(range_strings(&second.objects), ["b", "c"]);
}
