use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use canopy_live_crdt::{ContainerAddress, ContainerKind, LiveDoc, LiveEphemeralStore, LiveOp};
use canopy_protocol::{
    ApiScope, LiveClientMessage, LiveCloseReason, LiveErrorCode, LiveObjectId, LiveObjectKind,
    LiveOpenSync, LiveServerMessage, PluginInstanceId, Scope, TenantId, UserId,
};
use canopy_server_event_bus::{
    LiveObjectBusError, LiveObjectBusMessage, LiveObjectChannel, LiveObjectControlEvent,
    LiveObjectStream, MockLiveObjectBus,
};
use canopy_server_repositories::{
    live_object::{
        LiveObjectRecord, LiveObjectRepositoryError, LiveObjectState, LiveObjectUpdateRecord,
        MockLiveObjectRepository,
    },
    plugin::{AccessMode, InstanceAccess, MockPluginRepository},
    task::{MockTaskRepository, TaskId},
    tenant::MockTenantRepository,
    users::MockUserRepository,
};
use chrono::Utc;
use futures::stream::unfold;
use serde_json::json;
use tokio::sync::{Mutex, mpsc};
use uuid::Uuid;

use crate::{
    authn::{AuthenticatedPrincipal, AuthenticationContext},
    authz::AuthorizationService,
    tasks::{TaskContext, TaskError, TaskHandler},
};

use super::{
    CompactLiveObjectHandler, CompactLiveObjectTask, LiveObjectEffectHandler, LiveObjectEffectTask,
    LiveObjectService, LiveObjectServiceConfig, LiveObjectServiceError, LiveTransportError,
    MockLiveTransport,
};

fn mock_transport() -> (
    MockLiveTransport,
    mpsc::UnboundedSender<Result<LiveClientMessage, LiveTransportError>>,
    mpsc::UnboundedReceiver<LiveServerMessage>,
) {
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    let (out_tx, out_rx) = mpsc::unbounded_channel();
    let in_rx = Arc::new(Mutex::new(in_rx));

    let mut transport = MockLiveTransport::new();

    transport.expect_send().returning(move |message| {
        let result = out_tx.send(message).map_err(|_| LiveTransportError::Closed);

        Box::pin(async move { result })
    });

    transport.expect_recv().returning(move || {
        let in_rx = Arc::clone(&in_rx);

        Box::pin(async move { in_rx.lock().await.recv().await })
    });

    transport.expect_close().returning(|| Box::pin(async {}));

    (transport, in_tx, out_rx)
}

fn channel_stream() -> (
    mpsc::UnboundedSender<Result<LiveObjectBusMessage, canopy_server_event_bus::EventStreamError>>,
    LiveObjectStream,
) {
    let (tx, rx) = mpsc::unbounded_channel();

    let stream = Box::pin(unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    }));

    (tx, stream)
}

fn session_principal(tenant_id: TenantId, user_id: UserId) -> AuthenticatedPrincipal {
    AuthenticatedPrincipal {
        tenant_id,
        user_id,
        authentication: AuthenticationContext::Session {
            session_id: Uuid::new_v4(),
        },
    }
}

fn bearer_principal(
    tenant_id: TenantId,
    user_id: UserId,
    scopes: impl IntoIterator<Item = Scope>,
) -> AuthenticatedPrincipal {
    AuthenticatedPrincipal {
        tenant_id,
        user_id,
        authentication: AuthenticationContext::ApiToken {
            token_id: Uuid::new_v4().into(),
            scopes: scopes.into_iter().collect(),
            acp_session_id: None,
        },
    }
}

fn public_authz() -> Arc<AuthorizationService> {
    let mut plugins = MockPluginRepository::new();

    plugins.expect_access_path().returning(|_, _, id| {
        Ok(vec![InstanceAccess {
            id,
            mode: AccessMode::Public,
            member: false,
        }])
    });

    Arc::new(AuthorizationService::new(
        Arc::new(MockUserRepository::new()),
        Arc::new(MockTenantRepository::new()),
        Arc::new(plugins),
    ))
}

fn sample_record(
    instance_id: PluginInstanceId,
    object_id: LiveObjectId,
    user_id: UserId,
) -> LiveObjectRecord {
    let now = Utc::now();

    LiveObjectRecord {
        id: object_id,
        plugin_instance_id: instance_id,
        name: None,
        kind: LiveObjectKind::new("doc.v1").unwrap(),
        snapshot_seq: 0,
        latest_seq: 0,
        byte_size: 0,
        created_at: now,
        updated_at: now,
        created_by: user_id,
        updated_by: user_id,
    }
}

fn make_update_bytes(title: &str) -> Vec<u8> {
    let mut doc = LiveDoc::new();

    doc.apply_local_ops(
        &[LiveOp::MapSet {
            target: ContainerAddress::root("meta", ContainerKind::Map),
            key: "title".into(),
            value: title.into(),
        }],
        None,
    )
    .unwrap()
    .update_bytes
}

#[tokio::test]
async fn opens_syncs_rejects_invalid_and_acknowledges_updates() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let instance_id = PluginInstanceId::from(Uuid::from_u128(3));
    let object_id = LiveObjectId::from(Uuid::from_u128(4));

    let record = sample_record(instance_id, object_id, user_id);

    let mut repo = MockLiveObjectRepository::new();
    let rec_get = record.clone();
    let rec_state = record.clone();

    repo.expect_get()
        .returning(move |_, _| Ok(Some(rec_get.clone())));

    repo.expect_load_state().returning(move |_, _| {
        Ok(Some(LiveObjectState {
            record: rec_state.clone(),
            snapshot: None,
            updates: Vec::new(),
        }))
    });

    repo.expect_append_update()
        .returning(move |_, _, author, bytes| {
            Ok(LiveObjectUpdateRecord {
                seq: 1,
                author_id: author,
                update_bytes: bytes,
                created_at: Utc::now(),
            })
        });

    let mut bus = MockLiveObjectBus::new();
    let mut keepalive = Vec::new();

    bus.expect_subscribe().returning(move |_, _| {
        let (tx, stream) = channel_stream();
        keepalive.push(tx);

        Ok(stream)
    });

    bus.expect_publish().returning(|_, _, _| Ok(()));

    let service = Arc::new(LiveObjectService::new(
        Arc::new(repo),
        Arc::new(bus),
        public_authz(),
        None,
        None,
        LiveObjectServiceConfig::default(),
    ));

    let (transport, in_tx, mut out_rx) = mock_transport();
    let principal = session_principal(tenant_id, user_id);
    let svc = Arc::clone(&service);

    let handle = tokio::spawn(async move {
        svc.serve(&principal, object_id, transport).await;
    });

    in_tx
        .send(Ok(LiveClientMessage::Sync {
            version_vector: Vec::new(),
        }))
        .unwrap();

    let synced = out_rx.recv().await.unwrap();

    assert!(matches!(
        synced,
        LiveServerMessage::Synced {
            writable: true,
            seq: 0,
            sync: LiveOpenSync::Inline { reset: true, .. },
            ..
        }
    ));

    in_tx
        .send(Ok(LiveClientMessage::Update {
            client_tx_id: 1,
            payload: vec![0xff, 1, 2],
        }))
        .unwrap();

    let invalid = out_rx.recv().await.unwrap();

    assert!(matches!(
        invalid,
        LiveServerMessage::Error {
            client_tx_id: Some(1),
            code: LiveErrorCode::InvalidUpdate,
            ..
        }
    ));

    in_tx
        .send(Ok(LiveClientMessage::Update {
            client_tx_id: 2,
            payload: make_update_bytes("Spec"),
        }))
        .unwrap();

    let ack = out_rx.recv().await.unwrap();

    assert_eq!(
        ack,
        LiveServerMessage::Ack {
            client_tx_id: 2,
            seq: 1,
        }
    );

    drop(in_tx);
    handle.await.unwrap();
}

#[tokio::test]
async fn enforces_read_only_policy_and_read_only_api_scope() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let instance_id = PluginInstanceId::from(Uuid::from_u128(3));
    let object_id = LiveObjectId::from(Uuid::from_u128(4));

    let record = sample_record(instance_id, object_id, user_id);

    let mut repo = MockLiveObjectRepository::new();
    let rec_get = record.clone();
    let rec_state = record.clone();

    repo.expect_get()
        .returning(move |_, _| Ok(Some(rec_get.clone())));

    repo.expect_load_state().returning(move |_, _| {
        Ok(Some(LiveObjectState {
            record: rec_state.clone(),
            snapshot: None,
            updates: Vec::new(),
        }))
    });

    repo.expect_append_update().never();

    let mut bus = MockLiveObjectBus::new();
    let mut keepalive = Vec::new();

    bus.expect_subscribe().returning(move |_, _| {
        let (tx, stream) = channel_stream();
        keepalive.push(tx);

        Ok(stream)
    });

    bus.expect_publish().returning(|_, _, _| Ok(()));

    let service = Arc::new(LiveObjectService::new(
        Arc::new(repo),
        Arc::new(bus),
        public_authz(),
        None,
        None,
        LiveObjectServiceConfig::default(),
    ));

    let (transport, in_tx, mut out_rx) = mock_transport();
    let principal = bearer_principal(tenant_id, user_id, vec![ApiScope::Read.into()]);
    let svc = Arc::clone(&service);

    let handle = tokio::spawn(async move {
        svc.serve(&principal, object_id, transport).await;
    });

    in_tx
        .send(Ok(LiveClientMessage::Sync {
            version_vector: Vec::new(),
        }))
        .unwrap();

    let synced = out_rx.recv().await.unwrap();

    assert!(matches!(
        synced,
        LiveServerMessage::Synced {
            writable: false,
            ..
        }
    ));

    in_tx
        .send(Ok(LiveClientMessage::Update {
            client_tx_id: 9,
            payload: make_update_bytes("Blocked"),
        }))
        .unwrap();

    let denied = out_rx.recv().await.unwrap();

    assert!(matches!(
        denied,
        LiveServerMessage::Error {
            client_tx_id: Some(9),
            code: LiveErrorCode::ReadOnly,
            ..
        }
    ));

    drop(in_tx);
    handle.await.unwrap();
}

#[tokio::test]
async fn rejects_unauthorized_and_missing_objects_on_open_and_snapshot() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let instance_id = PluginInstanceId::from(Uuid::from_u128(3));
    let forbidden_id = LiveObjectId::from(Uuid::from_u128(4));
    let missing_id = LiveObjectId::from(Uuid::from_u128(5));

    let record = sample_record(instance_id, forbidden_id, user_id);

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_access_path()
        .returning(|_, _, _| Ok(Vec::new()));

    let authz = Arc::new(AuthorizationService::new(
        Arc::new(MockUserRepository::new()),
        Arc::new(MockTenantRepository::new()),
        Arc::new(plugins),
    ));

    let mut repo = MockLiveObjectRepository::new();

    repo.expect_get().returning(move |_, id| {
        if id == forbidden_id {
            Ok(Some(record.clone()))
        } else {
            Ok(None)
        }
    });

    let service = Arc::new(LiveObjectService::new(
        Arc::new(repo),
        Arc::new(MockLiveObjectBus::new()),
        authz,
        None,
        None,
        LiveObjectServiceConfig::default(),
    ));

    let principal = session_principal(tenant_id, user_id);

    assert!(matches!(
        service.snapshot_bytes(&principal, forbidden_id).await,
        Err(LiveObjectServiceError::Forbidden)
    ));

    assert!(matches!(
        service.snapshot_bytes(&principal, missing_id).await,
        Err(LiveObjectServiceError::NotFound)
    ));

    let (transport, _in_tx, mut out_rx) = mock_transport();
    let svc = Arc::clone(&service);
    let p2 = principal.clone();

    let handle = tokio::spawn(async move {
        svc.serve(&p2, forbidden_id, transport).await;
    });

    assert!(matches!(
        out_rx.recv().await.unwrap(),
        LiveServerMessage::Error {
            code: LiveErrorCode::Forbidden,
            ..
        }
    ));

    handle.await.unwrap();

    let (transport2, _in_tx2, mut out_rx2) = mock_transport();
    let svc2 = Arc::clone(&service);
    let p3 = principal.clone();

    let handle2 = tokio::spawn(async move {
        svc2.serve(&p3, missing_id, transport2).await;
    });

    assert!(matches!(
        out_rx2.recv().await.unwrap(),
        LiveServerMessage::Error {
            code: LiveErrorCode::NotFound,
            ..
        }
    ));

    handle2.await.unwrap();
}

#[tokio::test]
async fn access_changed_revokes_and_clears_presence_when_instance_access_is_lost() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let instance_id = PluginInstanceId::from(Uuid::from_u128(3));
    let object_id = LiveObjectId::from(Uuid::from_u128(4));

    let record = sample_record(instance_id, object_id, user_id);
    let stage = Arc::new(AtomicUsize::new(0));
    let stage_authz = Arc::clone(&stage);

    let mut plugins = MockPluginRepository::new();

    plugins.expect_access_path().returning(move |_, _, id| {
        if stage_authz.load(Ordering::SeqCst) == 0 {
            Ok(vec![InstanceAccess {
                id,
                mode: AccessMode::Public,
                member: false,
            }])
        } else {
            Ok(Vec::new())
        }
    });

    let authz = Arc::new(AuthorizationService::new(
        Arc::new(MockUserRepository::new()),
        Arc::new(MockTenantRepository::new()),
        Arc::new(plugins),
    ));

    let rec_get = record.clone();
    let rec_state = record.clone();
    let mut repo = MockLiveObjectRepository::new();

    repo.expect_get()
        .returning(move |_, _| Ok(Some(rec_get.clone())));

    repo.expect_load_state().returning(move |_, _| {
        Ok(Some(LiveObjectState {
            record: rec_state.clone(),
            snapshot: None,
            updates: Vec::new(),
        }))
    });

    let (ctrl_tx, ctrl_stream) = channel_stream();
    let ctrl_slot = Arc::new(Mutex::new(Some(ctrl_stream)));
    let mut keepalive = Vec::new();
    let presence_publishes = Arc::new(AtomicUsize::new(0));
    let presence_publishes_clone = Arc::clone(&presence_publishes);

    let mut bus = MockLiveObjectBus::new();

    bus.expect_subscribe().returning(move |_, channel| {
        if matches!(channel, LiveObjectChannel::Control(_)) {
            Ok(ctrl_slot.try_lock().unwrap().take().unwrap())
        } else {
            let (tx, stream) = channel_stream();
            keepalive.push(tx);

            Ok(stream)
        }
    });

    bus.expect_publish().returning(move |_, channel, _| {
        if matches!(channel, LiveObjectChannel::Presence(_)) {
            presence_publishes_clone.fetch_add(1, Ordering::SeqCst);
        }

        Ok(())
    });

    let service = Arc::new(LiveObjectService::new(
        Arc::new(repo),
        Arc::new(bus),
        authz,
        None,
        None,
        LiveObjectServiceConfig::default(),
    ));

    let (transport, in_tx, mut out_rx) = mock_transport();
    let principal = session_principal(tenant_id, user_id);
    let svc = Arc::clone(&service);

    let handle = tokio::spawn(async move {
        svc.serve(&principal, object_id, transport).await;
    });

    in_tx
        .send(Ok(LiveClientMessage::Sync {
            version_vector: Vec::new(),
        }))
        .unwrap();

    assert!(matches!(
        out_rx.recv().await.unwrap(),
        LiveServerMessage::Synced { writable: true, .. }
    ));

    // Revoke plugin instance access.
    stage.store(1, Ordering::SeqCst);

    ctrl_tx
        .send(Ok(LiveObjectBusMessage::Control(
            LiveObjectControlEvent::AccessChanged,
        )))
        .unwrap();

    assert_eq!(
        out_rx.recv().await.unwrap(),
        LiveServerMessage::Closed {
            reason: LiveCloseReason::AccessRevoked,
        }
    );

    handle.await.unwrap();

    assert_eq!(presence_publishes.load(Ordering::SeqCst), 1);

    drop(in_tx);
}

#[tokio::test]
async fn server_owned_presence_stamps_user_id_and_clears_on_close() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let instance_id = PluginInstanceId::from(Uuid::from_u128(3));
    let object_id = LiveObjectId::from(Uuid::from_u128(4));

    let record = sample_record(instance_id, object_id, user_id);

    let mut repo = MockLiveObjectRepository::new();
    let rec_get = record.clone();
    let rec_state = record.clone();

    repo.expect_get()
        .returning(move |_, _| Ok(Some(rec_get.clone())));

    repo.expect_load_state().returning(move |_, _| {
        Ok(Some(LiveObjectState {
            record: rec_state.clone(),
            snapshot: None,
            updates: Vec::new(),
        }))
    });

    let published = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
    let published_clone = Arc::clone(&published);
    let mut keepalive = Vec::new();
    let mut bus = MockLiveObjectBus::new();

    bus.expect_subscribe().returning(move |_, _| {
        let (tx, stream) = channel_stream();
        keepalive.push(tx);

        Ok(stream)
    });

    bus.expect_publish().returning(move |_, channel, message| {
        if matches!(channel, LiveObjectChannel::Presence(_))
            && let LiveObjectBusMessage::Presence { payload, .. } = message
        {
            published_clone.try_lock().unwrap().push(payload);
        }

        Ok(())
    });

    let service = Arc::new(LiveObjectService::new(
        Arc::new(repo),
        Arc::new(bus),
        public_authz(),
        None,
        None,
        LiveObjectServiceConfig::default(),
    ));

    let (transport, in_tx, mut out_rx) = mock_transport();
    let principal = session_principal(tenant_id, user_id);
    let svc = Arc::clone(&service);

    let handle = tokio::spawn(async move {
        svc.serve(&principal, object_id, transport).await;
    });

    in_tx
        .send(Ok(LiveClientMessage::Sync {
            version_vector: Vec::new(),
        }))
        .unwrap();

    let _ = out_rx.recv().await.unwrap();

    // Attempt to spoof another userId in presence payload.
    let spoofed = serde_json::to_vec(&json!({
        "userId": "spoofed-attacker",
        "name": "Alice",
        "anchor": 5,
    }))
    .unwrap();

    in_tx
        .send(Ok(LiveClientMessage::Presence { payload: spoofed }))
        .unwrap();

    drop(in_tx);
    handle.await.unwrap();

    let deltas = published.lock().await;

    assert_eq!(deltas.len(), 2);

    let mirror = LiveEphemeralStore::default();
    mirror.apply(&deltas[0]).unwrap();

    let map = mirror.states();
    let expected_key = format!("peer:{user_id}:1");

    assert_eq!(map[&expected_key]["userId"], json!(user_id.to_string()));
    assert_eq!(map[&expected_key]["name"], json!("Alice"));

    // Close tombstone removes the exact peer key.
    mirror.apply(&deltas[1]).unwrap();

    assert!(mirror.states().is_empty());
}

#[tokio::test]
async fn control_delete_event_closes_subscribed_client() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let instance_id = PluginInstanceId::from(Uuid::from_u128(3));
    let object_id = LiveObjectId::from(Uuid::from_u128(4));

    let record = sample_record(instance_id, object_id, user_id);

    let mut repo = MockLiveObjectRepository::new();
    let rec_get = record.clone();
    let rec_state = record.clone();

    repo.expect_get()
        .returning(move |_, _| Ok(Some(rec_get.clone())));

    repo.expect_load_state().returning(move |_, _| {
        Ok(Some(LiveObjectState {
            record: rec_state.clone(),
            snapshot: None,
            updates: Vec::new(),
        }))
    });

    let (ctrl_tx, ctrl_stream) = channel_stream();
    let ctrl_slot = Arc::new(Mutex::new(Some(ctrl_stream)));
    let mut keepalive = Vec::new();
    let mut bus = MockLiveObjectBus::new();

    bus.expect_subscribe().returning(move |_, channel| {
        if matches!(channel, LiveObjectChannel::Control(_)) {
            Ok(ctrl_slot.try_lock().unwrap().take().unwrap())
        } else {
            let (tx, stream) = channel_stream();
            keepalive.push(tx);

            Ok(stream)
        }
    });

    bus.expect_publish().returning(|_, _, _| Ok(()));

    let service = Arc::new(LiveObjectService::new(
        Arc::new(repo),
        Arc::new(bus),
        public_authz(),
        None,
        None,
        LiveObjectServiceConfig::default(),
    ));

    let (transport, in_tx, mut out_rx) = mock_transport();
    let principal = session_principal(tenant_id, user_id);
    let svc = Arc::clone(&service);

    let handle = tokio::spawn(async move {
        svc.serve(&principal, object_id, transport).await;
    });

    in_tx
        .send(Ok(LiveClientMessage::Sync {
            version_vector: Vec::new(),
        }))
        .unwrap();

    assert!(matches!(
        out_rx.recv().await.unwrap(),
        LiveServerMessage::Synced { writable: true, .. }
    ));

    ctrl_tx
        .send(Ok(LiveObjectBusMessage::Control(
            LiveObjectControlEvent::Deleted,
        )))
        .unwrap();

    assert_eq!(
        out_rx.recv().await.unwrap(),
        LiveServerMessage::Closed {
            reason: LiveCloseReason::Deleted,
        }
    );

    drop(in_tx);
    handle.await.unwrap();
}

#[tokio::test]
async fn enforces_limits_fetch_http_threshold_and_enqueues_compaction() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let instance_id = PluginInstanceId::from(Uuid::from_u128(3));
    let object_a = LiveObjectId::from(Uuid::from_u128(4));

    let rec_a = sample_record(instance_id, object_a, user_id);
    let seed_update = make_update_bytes("Large enough to exceed inline limit");

    let mut repo = MockLiveObjectRepository::new();
    let rec_a_get = rec_a.clone();

    repo.expect_get()
        .returning(move |_, _| Ok(Some(rec_a_get.clone())));

    let rec_a_state = rec_a.clone();
    let seed = seed_update.clone();

    repo.expect_load_state().returning(move |_, _| {
        Ok(Some(LiveObjectState {
            record: LiveObjectRecord {
                latest_seq: 1,
                byte_size: seed.len() as u64,
                ..rec_a_state.clone()
            },
            snapshot: None,
            updates: vec![LiveObjectUpdateRecord {
                seq: 1,
                author_id: user_id,
                update_bytes: seed.clone(),
                created_at: Utc::now(),
            }],
        }))
    });

    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_clone = Arc::clone(&attempts);

    repo.expect_append_update()
        .returning(move |_, _, author, bytes| {
            let n = attempts_clone.fetch_add(1, Ordering::SeqCst);

            if n == 0 {
                // First attempt returns TransactionConflict and is retried automatically.
                return Err(LiveObjectRepositoryError::TransactionConflict);
            }

            Ok(LiveObjectUpdateRecord {
                seq: 2,
                author_id: author,
                update_bytes: bytes,
                created_at: Utc::now(),
            })
        });

    let mut tasks = MockTaskRepository::new();

    tasks
        .expect_enqueue()
        .once()
        .withf(move |batch| {
            batch.len() == 1
                && batch[0].kind == "live_object.compact"
                && batch[0].dedupe_key.as_deref()
                    == Some(&format!("live_object:compact:{object_a}"))
        })
        .returning(|_| Ok(vec![TaskId::new()]));

    let mut keepalive = Vec::new();
    let mut bus = MockLiveObjectBus::new();

    bus.expect_subscribe().returning(move |_, _| {
        let (tx, stream) = channel_stream();
        keepalive.push(tx);

        Ok(stream)
    });

    bus.expect_publish().returning(|_, _, _| Ok(()));

    let config = LiveObjectServiceConfig {
        max_update_bytes: 512,
        max_document_bytes: 1024,
        inline_snapshot_limit_bytes: 4,
        compaction_update_threshold: 2,
        compaction_bytes_threshold: 10_000,
        max_updates_per_second: 10,
        ..LiveObjectServiceConfig::default()
    };

    let service = Arc::new(LiveObjectService::new(
        Arc::new(repo),
        Arc::new(bus),
        public_authz(),
        Some(Arc::new(tasks)),
        None,
        config,
    ));

    let (transport, in_tx, mut out_rx) = mock_transport();
    let principal = session_principal(tenant_id, user_id);
    let svc = Arc::clone(&service);

    let handle = tokio::spawn(async move {
        svc.serve(&principal, object_a, transport).await;
    });

    // Syncing object_a triggers FetchHttp because snapshot exceeds inline_snapshot_limit_bytes (4).
    in_tx
        .send(Ok(LiveClientMessage::Sync {
            version_vector: Vec::new(),
        }))
        .unwrap();

    assert!(matches!(
        out_rx.recv().await.unwrap(),
        LiveServerMessage::Synced {
            sync: LiveOpenSync::FetchHttp {
                snapshot_seq: 1,
                reset: true,
            },
            ..
        }
    ));

    // Oversized update exceeds max_update_bytes (512).
    in_tx
        .send(Ok(LiveClientMessage::Update {
            client_tx_id: 1,
            payload: vec![0u8; 600],
        }))
        .unwrap();

    assert!(matches!(
        out_rx.recv().await.unwrap(),
        LiveServerMessage::Error {
            client_tx_id: Some(1),
            code: LiveErrorCode::LimitExceeded,
            ..
        }
    ));

    // Valid update retries TransactionConflict, succeeds, and enqueues compaction at seq 2.
    in_tx
        .send(Ok(LiveClientMessage::Update {
            client_tx_id: 2,
            payload: make_update_bytes("Second"),
        }))
        .unwrap();

    assert_eq!(
        out_rx.recv().await.unwrap(),
        LiveServerMessage::Ack {
            client_tx_id: 2,
            seq: 2,
        }
    );

    assert_eq!(attempts.load(Ordering::SeqCst), 2);

    drop(in_tx);
    handle.await.unwrap();
}

#[tokio::test]
async fn append_update_failure_leaves_cached_doc_unchanged() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let instance_id = PluginInstanceId::from(Uuid::from_u128(3));
    let object_id = LiveObjectId::from(Uuid::from_u128(4));

    let record = sample_record(instance_id, object_id, user_id);

    let mut repo = MockLiveObjectRepository::new();
    let rec_get = record.clone();
    let rec_state = record.clone();

    repo.expect_get()
        .returning(move |_, _| Ok(Some(rec_get.clone())));

    repo.expect_load_state().returning(move |_, _| {
        Ok(Some(LiveObjectState {
            record: rec_state.clone(),
            snapshot: None,
            updates: Vec::new(),
        }))
    });

    repo.expect_append_update().once().returning(|_, _, _, _| {
        Err(LiveObjectRepositoryError::EngineError(anyhow::anyhow!(
            "db down"
        )))
    });

    let mut keepalive = Vec::new();
    let mut bus = MockLiveObjectBus::new();

    bus.expect_subscribe().returning(move |_, _| {
        let (tx, stream) = channel_stream();
        keepalive.push(tx);

        Ok(stream)
    });

    bus.expect_publish().returning(|_, _, _| Ok(()));

    let service = Arc::new(LiveObjectService::new(
        Arc::new(repo),
        Arc::new(bus),
        public_authz(),
        None,
        None,
        LiveObjectServiceConfig::default(),
    ));

    let (transport, in_tx, mut out_rx) = mock_transport();
    let principal = session_principal(tenant_id, user_id);
    let svc = Arc::clone(&service);
    let p_snap = principal.clone();

    let handle = tokio::spawn(async move {
        svc.serve(&principal, object_id, transport).await;
    });

    in_tx
        .send(Ok(LiveClientMessage::Sync {
            version_vector: Vec::new(),
        }))
        .unwrap();

    let _ = out_rx.recv().await.unwrap();

    in_tx
        .send(Ok(LiveClientMessage::Update {
            client_tx_id: 7,
            payload: make_update_bytes("ShouldNotPersist"),
        }))
        .unwrap();

    assert!(matches!(
        out_rx.recv().await.unwrap(),
        LiveServerMessage::Error {
            client_tx_id: Some(7),
            code: LiveErrorCode::Internal,
            ..
        }
    ));

    // Snapshot of the cached doc must NOT contain the failed update.
    let (seq, bytes) = service.snapshot_bytes(&p_snap, object_id).await.unwrap();
    let mut check_doc = LiveDoc::new();
    check_doc.hydrate(&bytes).unwrap();

    assert_eq!(seq, 0);
    assert_eq!(check_doc.to_json(), json!({}));

    drop(in_tx);
    handle.await.unwrap();
}

#[tokio::test]
async fn compact_handler_respects_thresholds_and_publishes_compacted_control() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let instance_id = PluginInstanceId::from(Uuid::from_u128(3));
    let object_id = LiveObjectId::from(Uuid::from_u128(4));

    let update_bytes = make_update_bytes("Hello");

    let state = LiveObjectState {
        record: LiveObjectRecord {
            latest_seq: 1,
            byte_size: update_bytes.len() as u64,
            ..sample_record(instance_id, object_id, user_id)
        },
        snapshot: None,
        updates: vec![LiveObjectUpdateRecord {
            seq: 1,
            author_id: user_id,
            update_bytes: update_bytes.clone(),
            created_at: Utc::now(),
        }],
    };

    // Below both thresholds -> skipped without calling compact or publish.
    let mut skip_repo = MockLiveObjectRepository::new();
    let skip_state = state.clone();

    skip_repo
        .expect_load_state()
        .once()
        .returning(move |_, _| Ok(Some(skip_state.clone())));

    skip_repo.expect_compact().never();

    let mut skip_bus = MockLiveObjectBus::new();
    skip_bus.expect_publish().never();

    let skip_service = Arc::new(LiveObjectService::new(
        Arc::new(skip_repo),
        Arc::new(skip_bus),
        public_authz(),
        None,
        None,
        LiveObjectServiceConfig {
            compaction_update_threshold: 10,
            compaction_bytes_threshold: 100_000,
            ..LiveObjectServiceConfig::default()
        },
    ));

    let skip_handler = CompactLiveObjectHandler::new(skip_service);

    skip_handler
        .handle(
            TaskContext {
                id: TaskId::new(),
                tenant_id,
            },
            CompactLiveObjectTask {
                live_object_id: object_id,
            },
        )
        .await
        .unwrap();

    // Meets threshold -> compacts and broadcasts Compacted control event.
    let mut run_repo = MockLiveObjectRepository::new();
    let run_state = state.clone();

    run_repo
        .expect_load_state()
        .once()
        .returning(move |_, _| Ok(Some(run_state.clone())));

    run_repo
        .expect_compact()
        .once()
        .withf(move |t, id, seq, bytes| {
            *t == tenant_id && *id == object_id && *seq == 1 && !bytes.is_empty()
        })
        .returning(|_, _, _, bytes| Ok(Some(bytes.len() as u64)));

    let mut run_bus = MockLiveObjectBus::new();

    run_bus
        .expect_publish()
        .once()
        .withf(move |t, channel, message| {
            *t == tenant_id
                && *channel == LiveObjectChannel::Control(object_id)
                && matches!(
                    message,
                    LiveObjectBusMessage::Control(LiveObjectControlEvent::Compacted {
                        snapshot_seq: 1,
                        ..
                    })
                )
        })
        .returning(|_, _, _| Ok(()));

    let run_service = Arc::new(LiveObjectService::new(
        Arc::new(run_repo),
        Arc::new(run_bus),
        public_authz(),
        None,
        None,
        LiveObjectServiceConfig {
            compaction_update_threshold: 1,
            compaction_bytes_threshold: 100_000,
            ..LiveObjectServiceConfig::default()
        },
    ));

    let run_handler = CompactLiveObjectHandler::new(run_service);

    run_handler
        .handle(
            TaskContext {
                id: TaskId::new(),
                tenant_id,
            },
            CompactLiveObjectTask {
                live_object_id: object_id,
            },
        )
        .await
        .unwrap();

    // InvalidRequest from compact maps to TaskError::Permanent.
    let mut err_repo = MockLiveObjectRepository::new();

    err_repo
        .expect_load_state()
        .once()
        .returning(move |_, _| Ok(Some(state.clone())));

    err_repo.expect_compact().once().returning(|_, _, _, _| {
        Err(LiveObjectRepositoryError::InvalidRequest(anyhow::anyhow!(
            "bad"
        )))
    });

    let err_service = Arc::new(LiveObjectService::new(
        Arc::new(err_repo),
        Arc::new(MockLiveObjectBus::new()),
        public_authz(),
        None,
        None,
        LiveObjectServiceConfig {
            compaction_update_threshold: 1,
            compaction_bytes_threshold: 100_000,
            ..LiveObjectServiceConfig::default()
        },
    ));

    let err_handler = CompactLiveObjectHandler::new(err_service);

    let err = err_handler
        .handle(
            TaskContext {
                id: TaskId::new(),
                tenant_id,
            },
            CompactLiveObjectTask {
                live_object_id: object_id,
            },
        )
        .await
        .unwrap_err();

    assert!(matches!(err, TaskError::Permanent(_)));
}

#[tokio::test]
async fn live_object_effect_handler_publishes_updates_controls_and_enqueues_compaction() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let instance_id = PluginInstanceId::from(Uuid::from_u128(3));
    let object_id = LiveObjectId::from(Uuid::from_u128(4));

    let update_bytes = make_update_bytes("Server edit");

    // Update above compaction threshold publishes Ops event and enqueues deduplicated compaction.
    let mut repo = MockLiveObjectRepository::new();

    let compacted_record = LiveObjectRecord {
        latest_seq: 5,
        snapshot_seq: 0,
        byte_size: update_bytes.len() as u64,
        ..sample_record(instance_id, object_id, user_id)
    };

    repo.expect_get()
        .once()
        .withf(move |t, id| *t == tenant_id && *id == object_id)
        .returning(move |_, _| Ok(Some(compacted_record.clone())));

    let mut bus = MockLiveObjectBus::new();
    let expected_bytes = update_bytes.clone();

    bus.expect_publish()
        .once()
        .withf(move |t, channel, message| {
            *t == tenant_id
                && *channel == LiveObjectChannel::Ops(object_id)
                && matches!(
                    message,
                    LiveObjectBusMessage::Update {
                        origin_node_id,
                        origin_conn_id: 0,
                        seq: 5,
                        author_id,
                        payload,
                    } if *origin_node_id == Uuid::nil()
                        && *author_id == user_id
                        && *payload == expected_bytes
                )
        })
        .returning(|_, _, _| Ok(()));

    bus.expect_publish()
        .once()
        .withf(move |t, channel, message| {
            *t == tenant_id
                && *channel == LiveObjectChannel::Control(object_id)
                && matches!(
                    message,
                    LiveObjectBusMessage::Control(LiveObjectControlEvent::Deleted)
                )
        })
        .returning(|_, _, _| Ok(()));

    let mut tasks = MockTaskRepository::new();

    tasks
        .expect_enqueue()
        .once()
        .withf(move |batch| {
            batch.len() == 1
                && batch[0].kind == "live_object.compact"
                && batch[0].dedupe_key.as_deref()
                    == Some(&format!("live_object:compact:{object_id}"))
        })
        .returning(|_| Ok(vec![TaskId::new()]));

    let wakeup = Arc::new(tokio::sync::Notify::new());
    let woken = wakeup.notified();
    tokio::pin!(woken);
    woken.as_mut().enable();

    let service = Arc::new(LiveObjectService::new(
        Arc::new(repo),
        Arc::new(bus),
        public_authz(),
        Some(Arc::new(tasks)),
        Some(Arc::clone(&wakeup)),
        LiveObjectServiceConfig {
            compaction_update_threshold: 5,
            compaction_bytes_threshold: 100_000,
            ..LiveObjectServiceConfig::default()
        },
    ));

    let handler = LiveObjectEffectHandler::new(service);

    handler
        .handle(
            TaskContext {
                id: TaskId::new(),
                tenant_id,
            },
            LiveObjectEffectTask::Update {
                live_object_id: object_id,
                seq: 5,
                author_id: user_id,
                update_bytes: update_bytes.clone(),
            },
        )
        .await
        .unwrap();

    woken.await;

    handler
        .handle(
            TaskContext {
                id: TaskId::new(),
                tenant_id,
            },
            LiveObjectEffectTask::Control {
                live_object_id: object_id,
                event: LiveObjectControlEvent::Deleted,
            },
        )
        .await
        .unwrap();

    // Bus failures map to TaskError::Retryable so the worker retries delivery.
    let mut err_bus = MockLiveObjectBus::new();

    err_bus
        .expect_publish()
        .once()
        .returning(|_, _, _| Err(LiveObjectBusError::InternalError(anyhow::anyhow!("down"))));

    let err_service = Arc::new(LiveObjectService::new(
        Arc::new(MockLiveObjectRepository::new()),
        Arc::new(err_bus),
        public_authz(),
        Some(Arc::new(MockTaskRepository::new())),
        None,
        LiveObjectServiceConfig {
            compaction_update_threshold: 5,
            compaction_bytes_threshold: 100_000,
            ..LiveObjectServiceConfig::default()
        },
    ));

    let err_handler = LiveObjectEffectHandler::new(err_service);

    let err = err_handler
        .handle(
            TaskContext {
                id: TaskId::new(),
                tenant_id,
            },
            LiveObjectEffectTask::Control {
                live_object_id: object_id,
                event: LiveObjectControlEvent::AccessChanged,
            },
        )
        .await
        .unwrap_err();

    assert!(matches!(err, TaskError::Retryable(_)));
}
