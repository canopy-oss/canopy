//! Backend-independent contract checks for `ObjectRepository`.
//!
//! Every check generates fresh random keys, so an adapter can safely share a
//! single database across the whole suite.

use canopy_server_repositories::object_store::{
    Action, CompositeKey, Direction, Key, Modification, Object, ObjectRepository, Put, Query,
    RangeFilter, Subscription,
};
use futures::StreamExt;
use serde_json::json;
use std::time::Duration;
use tokio::time::timeout;
use uuid::Uuid;

/// A fresh random collection key; collisions with other tests are impossible.
pub fn collection_key() -> Key {
    Key::new(format!("collection-{}", Uuid::new_v4()))
}

/// A fresh random range key.
pub fn range_key() -> Key {
    Key::new(format!("range-{}", Uuid::new_v4()))
}

pub fn composite_key(collection_key: Key, range_key: Option<Key>) -> CompositeKey {
    CompositeKey {
        collection_key,
        range_key,
    }
}

/// Contract queries only exercise the range part of a query: everything, in
/// ascending order.
pub fn query(collection_key: Key, range: Option<RangeFilter>) -> Query {
    Query {
        collection_key,
        range,
        limit: usize::MAX,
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

/// Waits for the next notification, failing the test if the stream stays
/// silent or ends early.
pub async fn next_event<'a>(stream: &mut Subscription<'a>, what: &str) -> Modification {
    timeout(Duration::from_secs(5), stream.next())
        .await
        .unwrap_or_else(|_| panic!("{what} notification timed out"))
        .unwrap_or_else(|| panic!("{what} notification: stream ended early"))
        .unwrap()
}

/// `put` supplies identity (revision, timestamps) on top of the caller's key
/// and value, and `get` round-trips the stored object.
pub async fn put_and_get<R: ObjectRepository>(repo: &R, tenant_id: &str) {
    let key = composite_key(collection_key(), Some(range_key()));
    let value = sample_value();

    let stored = repo
        .put(
            tenant_id,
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
        .get(tenant_id, key.clone())
        .await
        .unwrap()
        .expect("the object must exist after put");
    assert_object(&fetched, &stored);

    // A fresh key that was never stored resolves to None.
    assert!(
        repo.get(
            tenant_id,
            composite_key(collection_key(), Some(range_key()))
        )
        .await
        .unwrap()
        .is_none()
    );
}

/// `put` is insert-only: writing an existing key must fail and must not touch
/// the stored object.
pub async fn put_existing_errors<R: ObjectRepository>(repo: &R, tenant_id: &str) {
    let key = composite_key(collection_key(), Some(range_key()));

    let stored = repo
        .put(
            tenant_id,
            Put {
                key: key.clone(),
                value: sample_value(),
            },
        )
        .await
        .unwrap();

    assert!(
        repo.put(
            tenant_id,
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
        .get(tenant_id, key)
        .await
        .unwrap()
        .expect("the original object must be untouched");
    assert_object(&current, &stored);
}

/// A query returns every object in the collection, in range-key order, and
/// never leaks objects from other collections.
pub async fn query_collection<R: ObjectRepository>(repo: &R, tenant_id: &str) {
    let collection = collection_key();

    // One object without a range key plus one per range key.
    let mut expected = Vec::new();
    expected.push(
        repo.put(
            tenant_id,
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
            repo.put(
                tenant_id,
                Put {
                    key: composite_key(collection.clone(), Some(Key::new(range.to_string()))),
                    value: json!({"index": index + 1}),
                },
            )
            .await
            .unwrap(),
        );
    }

    let actual = repo
        .query(tenant_id, query(collection, None))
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

    // Ranged objects must come back ordered by range key.
    assert_eq!(
        range_strings(&actual),
        vec!["alpha".to_string(), "beta".to_string(), "gamma".to_string()]
    );

    // Other collections stay empty.
    assert!(
        repo.query(tenant_id, query(collection_key(), None))
            .await
            .unwrap()
            .is_empty()
    );
}

/// Range filters bound the result by range key: start is inclusive, end is
/// exclusive, and either side may be open.
pub async fn query_range_filter<R: ObjectRepository>(repo: &R, tenant_id: &str) {
    let collection = collection_key();

    for range in ["a", "b", "c", "d"] {
        repo.put(
            tenant_id,
            Put {
                key: composite_key(collection.clone(), Some(Key::new(range.to_string()))),
                value: json!(range),
            },
        )
        .await
        .unwrap();
    }

    // Start inclusive, end exclusive.
    let actual = repo
        .query(
            tenant_id,
            query(
                collection.clone(),
                Some(RangeFilter {
                    start: Some(Key::new("b".to_string())),
                    end: Some(Key::new("d".to_string())),
                }),
            ),
        )
        .await
        .unwrap();
    assert_eq!(
        range_strings(&actual),
        vec!["b".to_string(), "c".to_string()]
    );

    // An open start covers everything below the end.
    let actual = repo
        .query(
            tenant_id,
            query(
                collection.clone(),
                Some(RangeFilter {
                    start: None,
                    end: Some(Key::new("c".to_string())),
                }),
            ),
        )
        .await
        .unwrap();
    assert_eq!(
        range_strings(&actual),
        vec!["a".to_string(), "b".to_string()]
    );

    // An open end covers everything from the start.
    let actual = repo
        .query(
            tenant_id,
            query(
                collection.clone(),
                Some(RangeFilter {
                    start: Some(Key::new("c".to_string())),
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

    // A range past the last key is empty.
    let actual = repo
        .query(
            tenant_id,
            query(
                collection,
                Some(RangeFilter {
                    start: Some(Key::new("e".to_string())),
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
pub async fn delete<R: ObjectRepository>(repo: &R, tenant_id: &str) {
    let key = composite_key(collection_key(), Some(range_key()));

    let stored = repo
        .put(
            tenant_id,
            Put {
                key: key.clone(),
                value: sample_value(),
            },
        )
        .await
        .unwrap();

    let deleted = repo
        .delete(tenant_id, key.clone())
        .await
        .unwrap()
        .expect("delete must return the removed object");
    assert_object(&deleted, &stored);

    assert!(repo.get(tenant_id, key.clone()).await.unwrap().is_none());

    assert!(
        repo.delete(tenant_id, key).await.unwrap().is_none(),
        "deleting a missing key must resolve to None"
    );
}

/// A live query delivers only its own collection: an add and a delete arrive
/// with the object, and writes to other collections never do.
pub async fn live_changes<R: ObjectRepository>(repo: &R, tenant_id: &str) {
    let collection = collection_key();
    let mut stream = repo
        .live_query(tenant_id, query(collection.clone(), None))
        .await
        .unwrap();

    // Noise in other collections must never reach the stream: if the first
    // notification inspected is not ours, the subscription is leaking.
    for noise in 0..2 {
        repo.put(
            tenant_id,
            Put {
                key: composite_key(collection_key(), Some(Key::new(format!("noise-{noise}")))),
                value: json!({"noise": noise}),
            },
        )
        .await
        .unwrap();
    }

    let key = composite_key(collection.clone(), Some(Key::new("lively".to_string())));
    let stored = repo
        .put(
            tenant_id,
            Put {
                key: key.clone(),
                value: json!({"alive": true}),
            },
        )
        .await
        .unwrap();

    let event = next_event(&mut stream, "add").await;
    assert!(matches!(event.action, Action::Add));
    assert_object(&event.object, &stored);

    repo.delete(tenant_id, key).await.unwrap();

    let event = next_event(&mut stream, "remove").await;
    assert!(matches!(event.action, Action::Remove));
    assert_object(&event.object, &stored);

    assert!(
        timeout(Duration::from_millis(200), stream.next())
            .await
            .is_err(),
        "unexpected extra notification"
    );
}

/// Tenants can reuse an identical key without sharing reads, writes, deletes,
/// or live notifications, even while both tenant clients are cached.
pub async fn tenant_isolation<R: ObjectRepository>(
    repo: &R,
    tenant_id: &str,
    other_tenant_id: &str,
) {
    let collection = collection_key();
    let key = composite_key(collection.clone(), Some(range_key()));
    let mut stream = repo
        .live_query(tenant_id, query(collection.clone(), None))
        .await
        .unwrap();

    let other = repo
        .put(
            other_tenant_id,
            Put {
                key: key.clone(),
                value: json!({"tenant": "other"}),
            },
        )
        .await
        .unwrap();
    assert!(repo.get(tenant_id, key.clone()).await.unwrap().is_none());
    assert!(
        repo.query(tenant_id, query(collection.clone(), None))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(repo.delete(tenant_id, key.clone()).await.unwrap().is_none());

    let stored = repo
        .put(
            tenant_id,
            Put {
                key: key.clone(),
                value: json!({"tenant": "primary"}),
            },
        )
        .await
        .unwrap();
    let event = next_event(&mut stream, "tenant add").await;
    assert!(matches!(event.action, Action::Add));
    assert_object(&event.object, &stored);

    for (tenant, expected) in [(tenant_id, &stored), (other_tenant_id, &other)] {
        let fetched = repo.get(tenant, key.clone()).await.unwrap().unwrap();
        assert_object(&fetched, expected);
        let results = repo
            .query(tenant, query(collection.clone(), None))
            .await
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_object(&results[0], expected);
    }

    let deleted = repo
        .delete(other_tenant_id, key.clone())
        .await
        .unwrap()
        .unwrap();
    assert_object(&deleted, &other);
    assert!(
        repo.get(other_tenant_id, key.clone())
            .await
            .unwrap()
            .is_none()
    );
    let deleted = repo.delete(tenant_id, key).await.unwrap().unwrap();
    assert_object(&deleted, &stored);
    let event = next_event(&mut stream, "tenant remove").await;
    assert!(matches!(event.action, Action::Remove));
    assert_object(&event.object, &stored);
    assert!(
        timeout(Duration::from_millis(200), stream.next())
            .await
            .is_err(),
        "another tenant's write must not reach the subscription"
    );
}
