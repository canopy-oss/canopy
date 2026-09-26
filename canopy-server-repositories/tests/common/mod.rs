//! Backend-independent contract checks. Each function accepts any ObjectRepository
//! and uses fresh scopes, so adapters can share a database safely.
use canopy_server_repositories::object_store::{
    Action, NewObject, Object, ObjectContent, ObjectKey, ObjectRepository, ObjectScope,
};
use futures::StreamExt;
use serde_json::json;
use std::time::Duration;
use tokio::time::timeout;
use uuid::Uuid;

fn scope() -> ObjectScope {
    ObjectScope {
        room_id: Uuid::new_v4(),
        collection_id: Uuid::new_v4(),
    }
}

fn object() -> NewObject {
    NewObject::new(ObjectContent {
        author: Uuid::new_v4(),
        value: json!({"text": "hello 🌳", "nested": {"enabled": true}, "items": [1, null, "two"]}),
    })
}

// Creation supplies identity/content; the repository supplies timestamps.
// Keep the returned object as the expected value for reads and notifications.
async fn store<R: ObjectRepository>(repo: &R, scope: ObjectScope, input: NewObject) -> Object {
    let stored = repo.store_object(scope, input.clone()).await.unwrap();
    assert_eq!(stored.object_id, input.object_id);
    assert_eq!(stored.content.author, input.content.author);
    assert_eq!(stored.content.value, input.content.value);

    if let Some(updated_at) = stored.updated_at {
        assert!(updated_at >= stored.created_at);
    }

    stored
}

fn assert_object(actual: &Object, expected: &Object) {
    assert_eq!(actual.object_id, expected.object_id);
    assert_eq!(actual.created_at, expected.created_at);
    assert_eq!(actual.content.author, expected.content.author);
    assert_eq!(actual.content.value, expected.content.value);
}

pub async fn empty_scope<R: ObjectRepository>(repo: &R) {
    assert!(repo.fetch_objects(scope()).await.unwrap().is_empty());
}

pub async fn store_and_fetch<R: ObjectRepository>(repo: &R) {
    let scope = scope();

    let expected = [
        store(repo, scope.clone(), object()).await,
        store(repo, scope.clone(), object()).await,
    ];

    let actual = repo.fetch_objects(scope).await.unwrap();
    assert_eq!(actual.len(), expected.len());

    for expected in &expected {
        let actual = actual
            .iter()
            .find(|o| o.object_id == expected.object_id)
            .unwrap();

        assert_object(actual, expected);
        assert_eq!(actual.updated_at, expected.updated_at);
    }
}

pub async fn scope_isolation<R: ObjectRepository>(repo: &R) {
    let first = scope();

    let scopes = [
        first.clone(),
        ObjectScope {
            room_id: Uuid::new_v4(),
            ..first.clone()
        },
        ObjectScope {
            collection_id: Uuid::new_v4(),
            ..first
        },
    ];

    // Identical object IDs must coexist in different rooms and collections.
    let mut input = object();
    let mut expected = Vec::new();

    for (i, scope) in scopes.iter().enumerate() {
        input.content.value = json!({"scope": i});
        expected.push(store(repo, scope.clone(), input.clone()).await);
    }

    for (scope, expected) in scopes.into_iter().zip(expected) {
        let actual = repo.fetch_objects(scope).await.unwrap();
        assert_eq!(actual.len(), 1);
        assert_object(&actual[0], &expected);
        assert_eq!(actual[0].updated_at, expected.updated_at);
    }
}

pub async fn edit_existing<R: ObjectRepository>(repo: &R) {
    let scope = scope();
    let mut expected = store(repo, scope.clone(), object()).await;
    let untouched = store(repo, scope.clone(), object()).await;

    expected.content = ObjectContent {
        author: Uuid::new_v4(),
        value: json!({"replacement": [false, 42]}),
    };

    let key = ObjectKey {
        scope: scope.clone(),
        object_id: expected.object_id,
    };

    let edited = repo
        .edit_object(key, expected.content.clone())
        .await
        .unwrap();

    assert_object(&edited, &expected);
    assert!(edited.updated_at.is_some());
    assert!(edited.updated_at.unwrap() >= edited.created_at);
    let actual = repo.fetch_objects(scope).await.unwrap();
    assert_eq!(actual.len(), 2);

    let stored = actual
        .iter()
        .find(|o| o.object_id == expected.object_id)
        .unwrap();

    assert_object(stored, &expected);
    assert_eq!(stored.updated_at, edited.updated_at);

    assert_object(
        actual
            .iter()
            .find(|o| o.object_id == untouched.object_id)
            .unwrap(),
        &untouched,
    );
}

pub async fn edit_missing<R: ObjectRepository>(repo: &R) {
    let original_scope = scope();
    let original = store(repo, original_scope.clone(), object()).await;

    let wrong_scopes = [
        ObjectScope {
            room_id: Uuid::new_v4(),
            ..original_scope.clone()
        },
        ObjectScope {
            collection_id: Uuid::new_v4(),
            ..original_scope.clone()
        },
    ];

    for wrong_scope in wrong_scopes {
        let wrong_key = ObjectKey {
            scope: wrong_scope.clone(),
            object_id: original.object_id,
        };

        assert!(
            repo.edit_object(wrong_key, original.content.clone())
                .await
                .is_err()
        );

        assert!(repo.fetch_objects(wrong_scope).await.unwrap().is_empty());
    }

    let wrong_key = ObjectKey {
        scope: original_scope.clone(),
        object_id: Uuid::new_v4(),
    };

    assert!(
        repo.edit_object(wrong_key, original.content.clone())
            .await
            .is_err()
    );

    let actual = repo.fetch_objects(original_scope).await.unwrap();
    assert_eq!(actual.len(), 1);
    assert_object(&actual[0], &original);
}

pub async fn live_changes<R: ObjectRepository>(repo: &R) {
    let scope = scope();
    let mut stream = repo.stream_objects(scope.clone()).await.unwrap();

    // Foreign writes precede the matching write: an unfiltered stream fails
    // deterministically when its first notification is inspected.
    for foreign_scope in [
        ObjectScope {
            room_id: Uuid::new_v4(),
            ..scope.clone()
        },
        ObjectScope {
            collection_id: Uuid::new_v4(),
            ..scope.clone()
        },
    ] {
        store(repo, foreign_scope, object()).await;
    }

    let mut expected = store(repo, scope.clone(), object()).await;

    let event = timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("create notification timed out")
        .expect("stream ended")
        .unwrap();

    assert!(matches!(event.action, Action::Add));
    assert_object(&event.object, &expected);
    assert_eq!(event.object.updated_at, expected.updated_at);

    expected.content.value = json!({"edited": true});

    let key = ObjectKey {
        scope,
        object_id: expected.object_id,
    };

    let edited = repo
        .edit_object(key, expected.content.clone())
        .await
        .unwrap();

    let event = timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("edit notification timed out")
        .expect("stream ended")
        .unwrap();

    assert!(matches!(event.action, Action::Modify));
    assert_object(&event.object, &expected);
    assert_eq!(event.object.updated_at, edited.updated_at);

    assert!(
        timeout(Duration::from_millis(200), stream.next())
            .await
            .is_err(),
        "unexpected extra notification"
    );
}
