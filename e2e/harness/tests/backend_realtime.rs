//! Live backend E2E tests for `/api/events` WebSocket and `/api/live/{id}` + `/api/live/{id}/ws` CRDT sync.
//! In `distributed` profile, Client 1 connects to Node A and Client 2 connects to Node B to prove Redis fan-out.

use std::time::Duration;

use canopy_e2e::TestStack;
use canopy_live_crdt::{ContainerAddress, ContainerKind, LiveDoc, LiveOp};
use canopy_protocol::{
    LiveClientMessage, LiveObjectId, LiveOpenSync, LiveServerMessage, PluginInstanceId,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

#[tokio::test]
async fn events_websocket_fans_out_plugin_events_across_clients() {
    let stack = TestStack::start().await.expect("start e2e stack");
    let (_, alice_token) = stack
        .mint_admin_token(
            "acme",
            &["api:read", "api:write", "api:admin:read", "api:admin:write"],
        )
        .await
        .unwrap();

    let node_a = stack.client().with_bearer(&alice_token);
    let node_b = stack.secondary_client().with_bearer(&alice_token);

    let root_id = stack.root_plugin_instance_id(&node_a).await.unwrap();

    let created_space: Value = node_a
        .invoke_rpc(
            root_id,
            "create",
            json!({ "name": "Live Events Todo", "plugin_name": "@canopy/plugin-todo" }),
            None,
        )
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let todo_uuid: Uuid = created_space["data"]["plugin"]["instance_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let todo_instance = PluginInstanceId::from(todo_uuid);

    let mut ws_a = node_a.connect_events_ws().await.unwrap();
    let mut ws_b = node_b.connect_events_ws().await.unwrap();

    ws_a.subscribe(todo_instance).await.unwrap();
    ws_b.subscribe(todo_instance).await.unwrap();

    let create_resp = node_a
        .invoke_rpc(
            todo_uuid,
            "create",
            json!({ "title": "Broadcast across nodes" }),
            None,
        )
        .await
        .unwrap();
    assert_eq!(create_resp.status(), StatusCode::OK);

    let ev_a = ws_a.recv_event(Duration::from_secs(5)).await.unwrap();
    let ev_b = ws_b.recv_event(Duration::from_secs(5)).await.unwrap();

    assert_eq!(ev_a.name, "todo.created");
    assert_eq!(ev_a.payload["title"], "Broadcast across nodes");
    assert_eq!(ev_b.name, "todo.created");
    assert_eq!(ev_b.payload["title"], "Broadcast across nodes");

    ws_a.unsubscribe(todo_instance).await.unwrap();
    ws_b.unsubscribe(todo_instance).await.unwrap();
}

#[tokio::test]
async fn live_crdt_websocket_syncs_updates_presence_and_http_snapshot() {
    let stack = TestStack::start().await.expect("start e2e stack");
    let (_, token) = stack
        .mint_admin_token(
            "acme",
            &["api:read", "api:write", "api:admin:read", "api:admin:write"],
        )
        .await
        .unwrap();

    let node_a = stack.client().with_bearer(&token);
    let node_b = stack.secondary_client().with_bearer(&token);

    let root_id = stack.root_plugin_instance_id(&node_a).await.unwrap();

    let doc_space: Value = node_a
        .invoke_rpc(
            root_id,
            "create",
            json!({ "name": "CRDT Spec Doc", "plugin_name": "@canopy/plugin-document" }),
            None,
        )
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let doc_instance: Uuid = doc_space["data"]["plugin"]["instance_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    let opened: Value = node_a
        .invoke_rpc(doc_instance, "open_document", json!({}), None)
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let object_uuid: Uuid = opened["data"]["objectId"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let object_id = LiveObjectId::from(object_uuid);

    let mut ws_a = node_a.connect_live_ws(object_id).await.unwrap();
    let mut ws_b = node_b.connect_live_ws(object_id).await.unwrap();

    ws_a.send(&LiveClientMessage::Sync {
        version_vector: Vec::new(),
    })
    .await
    .unwrap();

    ws_b.send(&LiveClientMessage::Sync {
        version_vector: Vec::new(),
    })
    .await
    .unwrap();

    let synced_a = ws_a.recv(Duration::from_secs(5)).await.unwrap();
    let synced_b = ws_b.recv(Duration::from_secs(5)).await.unwrap();

    let mut doc_a = LiveDoc::new();
    let mut doc_b = LiveDoc::new();

    if let LiveServerMessage::Synced {
        writable,
        sync: LiveOpenSync::Inline { bytes, .. },
        ..
    } = synced_a
    {
        assert!(writable);

        if !bytes.is_empty() {
            doc_a.hydrate(&bytes).unwrap();
        }
    } else {
        panic!("expected Synced for client A");
    }

    if let LiveServerMessage::Synced {
        sync: LiveOpenSync::Inline { bytes, .. },
        ..
    } = synced_b
    {
        if !bytes.is_empty() {
            doc_b.hydrate(&bytes).unwrap();
        }
    } else {
        panic!("expected Synced for client B");
    }

    // Apply a structured Loro text edit on Client A and send it over `/api/live/{id}/ws`.
    let commit = doc_a
        .apply_local_ops(
            &[LiveOp::TextInsert {
                target: ContainerAddress::root("body", ContainerKind::Text),
                index: 0,
                text: "Hello collaborative CRDT!".into(),
            }],
            None,
        )
        .unwrap();

    assert!(!commit.update_bytes.is_empty());

    ws_a.send(&LiveClientMessage::Update {
        client_tx_id: 1,
        payload: commit.update_bytes,
    })
    .await
    .unwrap();

    let ack = ws_a.recv(Duration::from_secs(5)).await.unwrap();
    let ack_seq = match ack {
        LiveServerMessage::Ack { client_tx_id, seq } => {
            assert_eq!(client_tx_id, 1);
            assert!(seq >= 1);
            seq
        }
        other => panic!("expected Ack on client A, got {other:?}"),
    };

    // Client B receives the broadcast update (across Redis in distributed profile).
    let broadcast = ws_b.recv(Duration::from_secs(5)).await.unwrap();

    match broadcast {
        LiveServerMessage::Update { seq, payload, .. } => {
            assert_eq!(seq, ack_seq);
            doc_b.import_remote(&payload).unwrap();
        }
        other => panic!("expected Update on client B, got {other:?}"),
    }

    // Presence broadcast from A -> B (JSON presence payload validated by LiveObjectService).
    ws_a.send(&LiveClientMessage::Presence {
        payload: serde_json::to_vec(&json!({ "name": "Alice", "anchor": 12 })).unwrap(),
    })
    .await
    .unwrap();

    let presence = ws_b.recv(Duration::from_secs(5)).await.unwrap();
    assert!(matches!(presence, LiveServerMessage::Presence { .. }));

    // GET /api/live/{id} returns persisted binary snapshot with x-canopy-live-seq >= ack_seq.
    let snap_resp = node_b
        .get(&format!("/api/live/{object_uuid}"))
        .await
        .unwrap();
    assert_eq!(snap_resp.status(), StatusCode::OK);
    assert_eq!(
        snap_resp.headers()["content-type"],
        "application/octet-stream"
    );

    let snap_seq: u64 = snap_resp.headers()["x-canopy-live-seq"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(snap_seq >= ack_seq);

    let snap_bytes = snap_resp.bytes().await.unwrap();
    let mut fresh_doc = LiveDoc::new();
    fresh_doc.hydrate(&snap_bytes).unwrap();

    // Verify plugin-side read_document sees the synced markdown content.
    let doc_read: Value = node_b
        .invoke_rpc(doc_instance, "get_document", json!({}), None)
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        doc_read["data"]["markdown"]
            .as_str()
            .unwrap()
            .contains("Hello collaborative CRDT!")
    );
}
