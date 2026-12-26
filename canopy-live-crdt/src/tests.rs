use std::collections::BTreeMap;

use serde_json::json;

use crate::{
    ContainerAddress, ContainerKind, ENGINE_TAG_LORO_V1, LiveCrdtError, LiveDiffKind,
    LiveDiffOrigin, LiveDoc, LiveEphemeralStore, LiveOp, LiveSyncPayload, LiveValue,
};

#[test]
fn validates_engine_header_and_rejects_corrupt_payloads() {
    let mut doc = LiveDoc::new();

    let commit = doc
        .apply_local_ops(
            &[LiveOp::MapSet {
                target: ContainerAddress::root("meta", ContainerKind::Map),
                key: "title".into(),
                value: "Hello".into(),
            }],
            None,
        )
        .unwrap();

    assert_eq!(commit.update_bytes[0], ENGINE_TAG_LORO_V1);
    assert!(LiveDoc::validate_bytes(&commit.update_bytes).is_ok());

    assert!(matches!(
        LiveDoc::validate_bytes(&[]),
        Err(LiveCrdtError::InvalidPayload(_))
    ));

    assert!(matches!(
        LiveDoc::validate_bytes(&[0x99, 1, 2, 3]),
        Err(LiveCrdtError::UnsupportedEngine(0x99))
    ));

    assert!(matches!(
        LiveDoc::validate_bytes(&[ENGINE_TAG_LORO_V1, 0xff, 0x00, 0x13]),
        Err(LiveCrdtError::InvalidPayload(_))
    ));
}

#[test]
fn merges_concurrent_map_movable_list_tree_text_and_counter_across_peers() {
    let mut alice = LiveDoc::with_peer_id(1).unwrap();
    let mut bob = LiveDoc::with_peer_id(2).unwrap();

    let slides_addr = ContainerAddress::root("slides", ContainerKind::MovableList);
    let tree_addr = ContainerAddress::root("blocks", ContainerKind::Tree);
    let notes_addr = ContainerAddress::root("notes", ContainerKind::Text);
    let views_addr = ContainerAddress::root("views", ContainerKind::Counter);

    let init = alice
        .apply_local_ops(
            &[
                LiveOp::MovableListInsert {
                    target: slides_addr.clone(),
                    index: 0,
                    value: "s1".into(),
                },
                LiveOp::MovableListInsert {
                    target: slides_addr.clone(),
                    index: 1,
                    value: "s2".into(),
                },
                LiveOp::MovableListInsert {
                    target: slides_addr.clone(),
                    index: 2,
                    value: "s3".into(),
                },
                LiveOp::TreeCreate {
                    target: tree_addr.clone(),
                    client_ref: Some("tmp:p1".into()),
                    parent: None,
                    index: Some(0),
                    meta: Some(BTreeMap::from([("kind".into(), "paragraph".into())])),
                },
                LiveOp::MapSetContainer {
                    target: tree_addr.clone().tree_meta("tmp:p1"),
                    key: "body".into(),
                    kind: ContainerKind::Text,
                },
                LiveOp::TextInsert {
                    target: tree_addr.clone().tree_meta("tmp:p1").map_key("body"),
                    index: 0,
                    text: "Hello".into(),
                },
                LiveOp::TextInsert {
                    target: notes_addr.clone(),
                    index: 0,
                    text: "Draft".into(),
                },
                LiveOp::CounterInc {
                    target: views_addr.clone(),
                    delta: 1.0,
                },
            ],
            None,
        )
        .unwrap();

    assert!(init.meta.created_tree_nodes.contains_key("tmp:p1"));

    let bob_diffs = bob.import_remote(&init.update_bytes).unwrap();

    assert!(!bob_diffs.is_empty());
    assert_eq!(bob_diffs[0].origin, LiveDiffOrigin::Remote);

    let p1_id = init.meta.created_tree_nodes["tmp:p1"].clone();

    let alice_edit = alice
        .apply_local_ops(
            &[
                LiveOp::MovableListMove {
                    target: slides_addr.clone(),
                    from: 0,
                    to: 2,
                },
                LiveOp::TextInsert {
                    target: tree_addr.clone().tree_meta(&p1_id).map_key("body"),
                    index: 5,
                    text: " Alice".into(),
                },
                LiveOp::CounterInc {
                    target: views_addr.clone(),
                    delta: 2.0,
                },
            ],
            None,
        )
        .unwrap();

    let bob_edit = bob
        .apply_local_ops(
            &[
                LiveOp::TextInsert {
                    target: notes_addr.clone(),
                    index: 5,
                    text: " notes".into(),
                },
                LiveOp::CounterInc {
                    target: views_addr.clone(),
                    delta: 3.0,
                },
            ],
            None,
        )
        .unwrap();

    alice.import_remote(&bob_edit.update_bytes).unwrap();
    bob.import_remote(&alice_edit.update_bytes).unwrap();

    assert_eq!(alice.to_json(), bob.to_json());
    assert_eq!(alice.to_json()["slides"], json!(["s2", "s3", "s1"]));
    assert_eq!(alice.to_json()["notes"], json!("Draft notes"));
    assert_eq!(alice.to_json()["views"], json!(6.0));
}

#[test]
fn local_undo_and_redo_ignore_remote_edits() {
    let mut alice = LiveDoc::with_peer_id(1).unwrap();
    let mut bob = LiveDoc::with_peer_id(2).unwrap();

    let map = ContainerAddress::root("shapes", ContainerKind::Map);

    let a1 = alice
        .apply_local_ops(
            &[LiveOp::MapSet {
                target: map.clone(),
                key: "a".into(),
                value: 1.into(),
            }],
            Some("step-1"),
        )
        .unwrap();

    bob.import_remote(&a1.update_bytes).unwrap();

    let b1 = bob
        .apply_local_ops(
            &[LiveOp::MapSet {
                target: map.clone(),
                key: "b".into(),
                value: 2.into(),
            }],
            Some("bob-step"),
        )
        .unwrap();

    alice.import_remote(&b1.update_bytes).unwrap();

    assert!(alice.can_undo());

    let (undo_bytes, undo_diffs) = alice.undo().unwrap().expect("expected undo delta");

    assert_eq!(undo_diffs[0].origin, LiveDiffOrigin::Undo);

    bob.import_remote(&undo_bytes).unwrap();

    assert_eq!(alice.to_json()["shapes"], json!({ "b": 2 }));
    assert_eq!(bob.to_json()["shapes"], json!({ "b": 2 }));

    let (redo_bytes, redo_diffs) = alice.redo().unwrap().expect("expected redo delta");

    assert_eq!(redo_diffs[0].origin, LiveDiffOrigin::Redo);

    bob.import_remote(&redo_bytes).unwrap();

    assert_eq!(alice.to_json()["shapes"], json!({ "a": 1, "b": 2 }));
    assert_eq!(bob.to_json()["shapes"], json!({ "a": 1, "b": 2 }));
}

#[test]
fn shallow_snapshot_compaction_triggers_full_snapshot_for_lagging_peers() {
    let mut doc = LiveDoc::with_peer_id(10).unwrap();
    let text = ContainerAddress::root("body", ContainerKind::Text);

    doc.apply_local_ops(
        &[LiveOp::TextUpdate {
            target: text.clone(),
            text: "Initial".into(),
        }],
        None,
    )
    .unwrap();

    let lagging_vv = doc.encode_version_vector();

    for i in 0..50 {
        doc.apply_local_ops(
            &[LiveOp::TextUpdate {
                target: text.clone(),
                text: format!("Revision number {i}"),
            }],
            None,
        )
        .unwrap();
    }

    let shallow = doc.export_shallow_snapshot().unwrap();
    let mut restored = LiveDoc::with_peer_id(11).unwrap();

    restored.hydrate(&shallow).unwrap();

    assert!(restored.is_shallow());
    assert_eq!(restored.to_json(), doc.to_json());

    let sync_for_lagging = restored.export_sync_payload(&lagging_vv).unwrap();

    assert!(matches!(sync_for_lagging, LiveSyncPayload::FullSnapshot(_)));

    let fresh_vv = restored.encode_version_vector();

    let next = restored
        .apply_local_ops(
            &[LiveOp::TextInsert {
                target: text,
                index: 18,
                text: "!".into(),
            }],
            None,
        )
        .unwrap();

    let sync_for_fresh = restored.export_sync_payload(&fresh_vv).unwrap();

    assert!(matches!(sync_for_fresh, LiveSyncPayload::Delta(_)));

    doc.import_remote(&next.update_bytes).unwrap();

    assert_eq!(doc.to_json(), restored.to_json());
}

#[test]
fn map_diff_distinguishes_null_values_from_deletions_and_rejects_invalid_batches_atomically() {
    let mut doc = LiveDoc::with_peer_id(1).unwrap();
    let map = ContainerAddress::root("meta", ContainerKind::Map);

    let commit = doc
        .apply_local_ops(
            &[
                LiveOp::MapSet {
                    target: map.clone(),
                    key: "assignee".into(),
                    value: LiveValue::Null,
                },
                LiveOp::MapSet {
                    target: map.clone(),
                    key: "temp".into(),
                    value: "remove-me".into(),
                },
            ],
            None,
        )
        .unwrap();

    match &commit.diffs[0].diffs[0].diff {
        LiveDiffKind::Map { updated, deleted } => {
            assert_eq!(updated.get("assignee"), Some(&LiveValue::Null));
            assert!(deleted.is_empty());
        }
        other => panic!("expected map diff, got {other:?}"),
    }

    let del = doc
        .apply_local_ops(
            &[LiveOp::MapDelete {
                target: map.clone(),
                key: "temp".into(),
            }],
            None,
        )
        .unwrap();

    match &del.diffs[0].diffs[0].diff {
        LiveDiffKind::Map { updated, deleted } => {
            assert!(updated.is_empty());
            assert_eq!(deleted, &vec!["temp".to_owned()]);
        }
        other => panic!("expected map diff, got {other:?}"),
    }

    let before = doc.to_json();

    let err = doc.apply_local_ops(
        &[
            LiveOp::MapSet {
                target: map,
                key: "should_not_commit".into(),
                value: true.into(),
            },
            LiveOp::TreeDelete {
                target: ContainerAddress::root("nodes", ContainerKind::Tree),
                node_id: "not-a-valid-tree-id".into(),
            },
        ],
        None,
    );

    assert!(matches!(err, Err(LiveCrdtError::InvalidOperation(_))));
    assert_eq!(doc.to_json(), before);
}

#[test]
fn ephemeral_store_syncs_and_deletes_peer_presence() {
    let store_a = LiveEphemeralStore::default();
    let store_b = LiveEphemeralStore::default();

    let encoded = store_a
        .set("peer-1", &json!({ "cursor": { "x": 10, "y": 20 } }))
        .unwrap();

    store_b.apply(&encoded).unwrap();

    assert_eq!(
        store_b.states().get("peer-1"),
        Some(&json!({ "cursor": { "x": 10, "y": 20 } })),
    );

    let removed = store_a.delete("peer-1");

    store_b.apply(&removed).unwrap();

    assert!(!store_b.states().contains_key("peer-1"));

    // Stale updates from an older revision are ignored after deletion.
    store_b.apply(&encoded).unwrap();

    assert!(!store_b.states().contains_key("peer-1"));
}
