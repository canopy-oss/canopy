//! Backend-independent contract checks for `PluginRepository` object operations.
//!
//! Every check generates fresh random keys, so an adapter can safely share a
//! single database across the whole suite.

use canopy_server_repositories::{
    plugin::{
        CollectionKey, CompositeKey, Direction, Object, PluginInstanceId, PluginRepository, Put,
        Query, RangeFilter, RangeKey,
    },
    tenant::TenantId,
};
use serde_json::json;
use uuid::Uuid;

/// A fresh random collection key; collisions with other tests are impossible.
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

/// Contract queries only exercise the range part of a query: everything, in
/// ascending order.
pub fn query(collection_key: CollectionKey, range: Option<RangeFilter>) -> Query {
    Query {
        collection_key,
        range,
        limit: u64::MAX,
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

/// `put` is insert-only: writing an existing key must fail and must not touch
/// the stored object.
pub async fn put_existing_errors<R: PluginRepository>(
    repo: &R,
    tenant_id: TenantId,
    instance_id: PluginInstanceId,
) {
    let key = composite_key(collection_key(), Some(range_key()));

    let stored = repo
        .put_object(
            tenant_id,
            instance_id,
            Put {
                key: key.clone(),
                value: sample_value(),
            },
        )
        .await
        .unwrap();

    assert!(
        repo.put_object(
            tenant_id,
            instance_id,
            Put {
                key: key.clone(),
                value: json!({"replacement": true}),
            }
        )
        .await
        .is_err(),
        "put must reject an existing key"
    );

    let current = repo
        .get_object(tenant_id, instance_id, key)
        .await
        .unwrap()
        .expect("the original object must be untouched");

    assert_object(&current, &stored);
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
        .unwrap();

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
            .is_empty()
    );
}

/// Range filters bound the result by range key: start is inclusive, end is
/// exclusive, and either side may be open.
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
        .unwrap();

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
        .unwrap();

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
        .unwrap();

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
        .unwrap();

    assert!(actual.is_empty());
}

/// `delete` returns the removed object and the key resolves to None from then
/// on; deleting a missing key also resolves to None.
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

/// Tenants can reuse an identical key without sharing reads, writes, or
/// deletes, even while both tenant clients are cached.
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
            .unwrap();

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
