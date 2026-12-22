use std::sync::Arc;

use canopy_plugin_cache::{PluginIdentity, PluginName, PluginVersion};
use canopy_protocol::{
    MethodDescriptor, ParameterSchema, PluginApiManifest,
    rpc::{PluginStatus, RpcCode, RpcRequest},
};
use canopy_server_event_bus::{EventSource, MockEventBus};
use canopy_server_repositories::{
    idempotency::{
        ClaimOutcome, IdempotencyRecord, IdempotencyResponse, IdempotencyScope, IdempotencyStatus,
        MockIdempotencyRepository,
    },
    plugin::{
        AccessMode, InstanceAccess, MockPluginRepository, MockPluginRepositoryTransaction,
        PluginInstance, PluginPolicy, PluginRepository, PluginRepositoryTransaction,
    },
    tenant::{MockTenantRepository, TenantId},
    users::{MockUserRepository, UserId},
};
use chrono::{Duration as ChronoDuration, Utc};
use uuid::Uuid;

use super::*;

fn sample_instance(id: PluginInstanceId) -> PluginInstance {
    let now = Utc::now();

    PluginInstance {
        id,
        identity: PluginIdentity::new(
            PluginName::new("example/plugin").unwrap(),
            PluginVersion::new("1.0.0").unwrap(),
        ),
        parent: None,
        config: Default::default(),
        metadata: Default::default(),
        created_at: now,
        updated_at: now,
        created_by: Uuid::from_u128(5).into(),
        updated_by: Uuid::from_u128(5).into(),
    }
}

fn public_access(id: PluginInstanceId) -> Vec<InstanceAccess> {
    vec![InstanceAccess {
        id,
        mode: AccessMode::Public,
        member: false,
    }]
}

fn authorization(plugins: Arc<dyn PluginRepository>) -> Arc<AuthorizationService> {
    Arc::new(AuthorizationService::new(
        Arc::new(MockUserRepository::new()),
        Arc::new(MockTenantRepository::new()),
        plugins,
    ))
}

#[tokio::test]
async fn describe_instance_caches_manifest_from_executor() {
    let tenant_id: TenantId = Uuid::from_u128(1).into();
    let user_id: UserId = Uuid::from_u128(5).into();
    let instance_id: PluginInstanceId = Uuid::from_u128(2).into();

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_access_path()
        .returning(|_, _, id| Ok(public_access(id)));

    plugins
        .expect_get_instance()
        .returning(|_, id| Ok(Some(sample_instance(id))));

    let mut executor = MockPluginExecutor::new();

    executor.expect_describe().once().returning(|_| {
        Ok(PluginData::new(
            PluginApiManifest {
                description: Some("Mocked plugin".into()),
                config_schema: None,
                methods: vec![MethodDescriptor {
                    name: "ping".into(),
                    description: Some("Health ping".into()),
                    input_schema: ParameterSchema::object(),
                }],
                events: vec![],
            },
            128,
        ))
    });

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    let service = PluginService::new(
        plugins.clone(),
        Arc::new(MockIdempotencyRepository::new()),
        Arc::new(canopy_server_repositories::users::MockUserRepository::new()),
        authorization(plugins),
        Arc::new(MockEventBus::new()),
        Arc::new(crate::acp::MockAcpEventProcessor::new()),
        Arc::new(executor),
        PluginServiceConfig::default(),
    );

    let first = service
        .describe_instance(
            &crate::authn::AuthenticatedPrincipal::session(tenant_id, user_id, uuid::Uuid::nil()),
            instance_id,
        )
        .await
        .unwrap();

    let second = service
        .describe_instance(
            &crate::authn::AuthenticatedPrincipal::session(tenant_id, user_id, uuid::Uuid::nil()),
            instance_id,
        )
        .await
        .unwrap();

    assert_eq!(first.manifest.description.as_deref(), Some("Mocked plugin"));
    assert_eq!(first.manifest.methods[0].name, "ping");
    assert!(Arc::ptr_eq(&first.manifest, &second.manifest));
}

#[tokio::test]
async fn describe_instance_rejects_unauthorized_caller() {
    let tenant_id: TenantId = Uuid::from_u128(1).into();
    let user_id: UserId = Uuid::from_u128(5).into();
    let instance_id: PluginInstanceId = Uuid::from_u128(2).into();

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_access_path()
        .once()
        .returning(|_, _, _| Ok(Vec::new()));

    plugins.expect_get_instance().never();

    let mut executor = MockPluginExecutor::new();
    executor.expect_describe().never();

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    let service = PluginService::new(
        plugins.clone(),
        Arc::new(MockIdempotencyRepository::new()),
        Arc::new(canopy_server_repositories::users::MockUserRepository::new()),
        authorization(plugins),
        Arc::new(MockEventBus::new()),
        Arc::new(crate::acp::MockAcpEventProcessor::new()),
        Arc::new(executor),
        PluginServiceConfig::default(),
    );

    let result = service
        .describe_instance(
            &crate::authn::AuthenticatedPrincipal::session(tenant_id, user_id, uuid::Uuid::nil()),
            instance_id,
        )
        .await;

    assert!(matches!(
        result,
        Err(PluginServiceError::PluginInstanceNotFound)
    ));
}

#[tokio::test]
async fn execute_rpc_resolves_inherited_events_commits_and_publishes() {
    let tenant_id: TenantId = Uuid::from_u128(1).into();
    let user_id: UserId = Uuid::from_u128(5).into();
    let instance_id: PluginInstanceId = Uuid::from_u128(2).into();

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_access_path()
        .once()
        .returning(|_, _, id| Ok(public_access(id)));

    plugins
        .expect_get_instance()
        .once()
        .returning(|_, id| Ok(Some(sample_instance(id))));

    plugins.expect_begin_transaction().once().returning(|_, _| {
        let mut tx = MockPluginRepositoryTransaction::new();

        tx.expect_access()
            .once()
            .returning(|id, _| Ok(public_access(id)));

        tx.expect_effective_policy()
            .once()
            .returning(|_| Ok(PluginPolicy::Public));

        tx.expect_complete_idempotency_key()
            .once()
            .returning(|_, _, _| Ok(true));

        tx.expect_commit().once().returning(|| Ok(()));
        tx.expect_rollback().never();

        Ok(Box::new(tx) as Box<dyn PluginRepositoryTransaction>)
    });

    let mut executor = MockPluginExecutor::new();

    executor
        .expect_invoke()
        .once()
        .returning(move |invocation, _runtime| {
            assert_eq!(invocation.function, "create");

            Ok(InvocationOutput {
                data: PluginData::new(serde_json::json!({ "ok": true }), 11),
                events: PluginData::new(
                    vec![EmittedPluginEvent {
                        name: "item.created".into(),
                        payload: serde_json::json!({ "id": "1" }),
                        access: PluginPolicy::Inherited,
                    }],
                    10,
                ),
            })
        });

    let mut events = MockEventBus::new();

    events
        .expect_publish()
        .once()
        .withf(move |tid, msg| {
            *tid == tenant_id
                && msg.event.name == "item.created"
                && msg.event.source == EventSource::PluginInstance { instance_id }
                && msg.access == PluginPolicy::Public
        })
        .returning(|_, _| Ok(()));

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    let mut acp = crate::acp::MockAcpEventProcessor::new();

    acp.expect_on_plugin_event()
        .once()
        .returning(|_, _, _, _, _, _| Ok(()));

    let mut idempotency = MockIdempotencyRepository::new();

    idempotency
        .expect_claim()
        .once()
        .returning(|_| Ok(ClaimOutcome::Acquired));

    let service = PluginService::new(
        plugins.clone(),
        Arc::new(idempotency),
        Arc::new(canopy_server_repositories::users::MockUserRepository::new()),
        authorization(plugins),
        Arc::new(events),
        Arc::new(acp),
        Arc::new(executor),
        PluginServiceConfig::default(),
    );

    let response = service
        .execute_rpc(
            &crate::authn::AuthenticatedPrincipal::session(tenant_id, user_id, uuid::Uuid::nil()),
            instance_id,
            RpcRequest {
                function: "create".into(),
                data: serde_json::json!({ "title": "hello" }),
            },
            IdempotencyKey::generate(),
        )
        .await
        .unwrap();

    assert_eq!(response, serde_json::json!({ "ok": true }));
}

#[tokio::test]
async fn execute_rpc_rolls_back_and_skips_events_on_plugin_error() {
    let tenant_id: TenantId = Uuid::from_u128(1).into();
    let user_id: UserId = Uuid::from_u128(5).into();
    let instance_id: PluginInstanceId = Uuid::from_u128(2).into();

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_access_path()
        .once()
        .returning(|_, _, id| Ok(public_access(id)));

    plugins
        .expect_get_instance()
        .once()
        .returning(|_, id| Ok(Some(sample_instance(id))));

    plugins.expect_begin_transaction().once().returning(|_, _| {
        let mut tx = MockPluginRepositoryTransaction::new();

        tx.expect_access()
            .once()
            .returning(|id, _| Ok(public_access(id)));
        tx.expect_commit().never();
        tx.expect_rollback().once().returning(|| Ok(()));

        Ok(Box::new(tx) as Box<dyn PluginRepositoryTransaction>)
    });

    let mut executor = MockPluginExecutor::new();

    executor.expect_invoke().once().returning(|_, _| {
        Err(PluginExecutorError::PluginError(PluginData::new(
            PluginStatus::new(RpcCode::InvalidArgument, "bad input"),
            0,
        )))
    });

    let mut events = MockEventBus::new();
    events.expect_publish().never();

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    let mut acp = crate::acp::MockAcpEventProcessor::new();

    acp.expect_on_plugin_event().never();

    let mut idempotency = MockIdempotencyRepository::new();

    idempotency
        .expect_claim()
        .once()
        .returning(|_| Ok(ClaimOutcome::Acquired));

    idempotency
        .expect_complete()
        .once()
        .withf(|_, _, response| {
            response
                == &IdempotencyResponse::Error(
                    serde_json::to_value(PluginStatus::new(RpcCode::InvalidArgument, "bad input"))
                        .unwrap(),
                )
        })
        .returning(|_, _, _| Ok(true));

    let service = PluginService::new(
        plugins.clone(),
        Arc::new(idempotency),
        Arc::new(canopy_server_repositories::users::MockUserRepository::new()),
        authorization(plugins),
        Arc::new(events),
        Arc::new(acp),
        Arc::new(executor),
        PluginServiceConfig::default(),
    );

    let error = service
        .execute_rpc(
            &crate::authn::AuthenticatedPrincipal::session(tenant_id, user_id, uuid::Uuid::nil()),
            instance_id,
            RpcRequest {
                function: "create".into(),
                data: serde_json::json!({}),
            },
            IdempotencyKey::generate(),
        )
        .await
        .unwrap_err();

    assert!(matches!(
        error,
        PluginServiceError::PluginError(PluginStatus {
            code: RpcCode::InvalidArgument,
            ..
        })
    ));
}

#[tokio::test]
async fn execute_rpc_rejects_oversized_plugin_error_details_as_plugin_fault() {
    let tenant_id: TenantId = Uuid::from_u128(1).into();
    let user_id: UserId = Uuid::from_u128(5).into();
    let instance_id: PluginInstanceId = Uuid::from_u128(2).into();

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_access_path()
        .once()
        .returning(|_, _, id| Ok(public_access(id)));

    plugins
        .expect_get_instance()
        .once()
        .returning(|_, id| Ok(Some(sample_instance(id))));

    plugins.expect_begin_transaction().once().returning(|_, _| {
        let mut tx = MockPluginRepositoryTransaction::new();

        tx.expect_access()
            .once()
            .returning(|id, _| Ok(public_access(id)));
        tx.expect_commit().never();
        tx.expect_rollback().once().returning(|| Ok(()));

        Ok(Box::new(tx) as Box<dyn PluginRepositoryTransaction>)
    });

    let mut executor = MockPluginExecutor::new();

    executor.expect_invoke().once().returning(|_, _| {
        Err(PluginExecutorError::PluginError(PluginData::new(
            PluginStatus::new(RpcCode::InvalidArgument, "bad input"),
            128,
        )))
    });

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    let mut idempotency = MockIdempotencyRepository::new();

    idempotency
        .expect_claim()
        .once()
        .returning(|_| Ok(ClaimOutcome::Acquired));

    idempotency
        .expect_release()
        .once()
        .returning(|_, _| Ok(true));

    let service = PluginService::new(
        plugins.clone(),
        Arc::new(idempotency),
        Arc::new(canopy_server_repositories::users::MockUserRepository::new()),
        authorization(plugins),
        Arc::new(MockEventBus::new()),
        Arc::new(crate::acp::MockAcpEventProcessor::new()),
        Arc::new(executor),
        PluginServiceConfig {
            max_payload_bytes: 64,
            ..PluginServiceConfig::default()
        },
    );

    let error = service
        .execute_rpc(
            &crate::authn::AuthenticatedPrincipal::session(tenant_id, user_id, uuid::Uuid::nil()),
            instance_id,
            RpcRequest {
                function: "create".into(),
                data: serde_json::json!({}),
            },
            IdempotencyKey::generate(),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, PluginServiceError::PluginFault(_)));
}

#[tokio::test]
async fn execute_rpc_rejects_oversized_payload_before_authorization() {
    let mut plugins = MockPluginRepository::new();
    plugins.expect_access_path().never();

    let mut executor = MockPluginExecutor::new();
    executor.expect_invoke().never();

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    let config = PluginServiceConfig::default().with_max_payload_bytes(8);

    let service = PluginService::new(
        plugins.clone(),
        Arc::new(MockIdempotencyRepository::new()),
        Arc::new(canopy_server_repositories::users::MockUserRepository::new()),
        authorization(plugins),
        Arc::new(MockEventBus::new()),
        Arc::new(crate::acp::MockAcpEventProcessor::new()),
        Arc::new(executor),
        config,
    );

    let error = service
        .execute_rpc(
            &crate::authn::AuthenticatedPrincipal::session(
                Uuid::from_u128(1).into(),
                Uuid::from_u128(5).into(),
                Uuid::nil(),
            ),
            Uuid::from_u128(2).into(),
            RpcRequest {
                function: "create".into(),
                data: serde_json::json!({ "title": "too long payload" }),
            },
            IdempotencyKey::generate(),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, PluginServiceError::PayloadTooLarge));
}

#[tokio::test]
async fn execute_rpc_does_not_publish_events_when_commit_fails() {
    let tenant_id: TenantId = Uuid::from_u128(1).into();
    let user_id: UserId = Uuid::from_u128(5).into();
    let instance_id: PluginInstanceId = Uuid::from_u128(2).into();

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_access_path()
        .once()
        .returning(|_, _, id| Ok(public_access(id)));

    plugins
        .expect_get_instance()
        .once()
        .returning(|_, id| Ok(Some(sample_instance(id))));

    plugins.expect_begin_transaction().once().returning(|_, _| {
        let mut tx = MockPluginRepositoryTransaction::new();

        tx.expect_access()
            .once()
            .returning(|id, _| Ok(public_access(id)));

        tx.expect_complete_idempotency_key()
            .once()
            .returning(|_, _, _| Ok(true));

        tx.expect_commit()
            .once()
            .returning(|| Err(PluginRepositoryError::TransactionConflict));

        Ok(Box::new(tx) as Box<dyn PluginRepositoryTransaction>)
    });

    let mut executor = MockPluginExecutor::new();

    executor.expect_invoke().once().returning(move |_, _| {
        Ok(InvocationOutput {
            data: PluginData::new(serde_json::json!({ "ok": true }), 11),
            events: PluginData::new(
                vec![EmittedPluginEvent {
                    name: "item.created".into(),
                    payload: serde_json::json!({}),
                    access: PluginPolicy::Public,
                }],
                2,
            ),
        })
    });

    let mut events = MockEventBus::new();
    events.expect_publish().never();

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    let mut acp = crate::acp::MockAcpEventProcessor::new();

    acp.expect_on_plugin_event().never();

    let mut idempotency = MockIdempotencyRepository::new();

    idempotency
        .expect_claim()
        .once()
        .returning(|_| Ok(ClaimOutcome::Acquired));

    idempotency
        .expect_release()
        .once()
        .returning(|_, _| Ok(true));

    let service = PluginService::new(
        plugins.clone(),
        Arc::new(idempotency),
        Arc::new(canopy_server_repositories::users::MockUserRepository::new()),
        authorization(plugins),
        Arc::new(events),
        Arc::new(acp),
        Arc::new(executor),
        PluginServiceConfig::default(),
    );

    let error = service
        .execute_rpc(
            &crate::authn::AuthenticatedPrincipal::session(tenant_id, user_id, uuid::Uuid::nil()),
            instance_id,
            RpcRequest {
                function: "create".into(),
                data: serde_json::json!({}),
            },
            IdempotencyKey::generate(),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, PluginServiceError::InternalEngineError(_)));
}

#[tokio::test]
async fn execute_rpc_rejects_oversized_executor_response_and_rolls_back() {
    let tenant_id: TenantId = Uuid::from_u128(1).into();
    let user_id: UserId = Uuid::from_u128(5).into();
    let instance_id: PluginInstanceId = Uuid::from_u128(2).into();

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_access_path()
        .once()
        .returning(|_, _, id| Ok(public_access(id)));

    plugins
        .expect_get_instance()
        .once()
        .returning(|_, id| Ok(Some(sample_instance(id))));

    plugins.expect_begin_transaction().once().returning(|_, _| {
        let mut tx = MockPluginRepositoryTransaction::new();

        tx.expect_access()
            .once()
            .returning(|id, _| Ok(public_access(id)));
        tx.expect_commit().never();
        tx.expect_rollback().once().returning(|| Ok(()));

        Ok(Box::new(tx) as Box<dyn PluginRepositoryTransaction>)
    });

    let mut executor = MockPluginExecutor::new();

    executor.expect_invoke().once().returning(|_, _| {
        Ok(InvocationOutput {
            data: PluginData::new(serde_json::json!({ "ok": true }), 1024),
            events: PluginData::new(Vec::new(), 0),
        })
    });

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    let config = PluginServiceConfig::default().with_max_payload_bytes(64);

    let mut idempotency = MockIdempotencyRepository::new();

    idempotency
        .expect_claim()
        .once()
        .returning(|_| Ok(ClaimOutcome::Acquired));

    idempotency
        .expect_release()
        .once()
        .returning(|_, _| Ok(true));

    let service = PluginService::new(
        plugins.clone(),
        Arc::new(idempotency),
        Arc::new(canopy_server_repositories::users::MockUserRepository::new()),
        authorization(plugins),
        Arc::new(MockEventBus::new()),
        Arc::new(crate::acp::MockAcpEventProcessor::new()),
        Arc::new(executor),
        config,
    );

    let error = service
        .execute_rpc(
            &crate::authn::AuthenticatedPrincipal::session(tenant_id, user_id, uuid::Uuid::nil()),
            instance_id,
            RpcRequest {
                function: "list".into(),
                data: serde_json::json!({}),
            },
            IdempotencyKey::generate(),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, PluginServiceError::PluginFault(_)));
}

#[tokio::test]
async fn execute_rpc_dispatches_acp_events_only_after_commit() {
    use crate::acp::MockAcpEventProcessor;

    let tenant_id = TenantId::from(Uuid::new_v4());
    let user_id = UserId::from(Uuid::new_v4());
    let instance_id = PluginInstanceId::from(Uuid::new_v4());
    let inst = sample_instance(instance_id);

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_access_path()
        .returning(|_, _, id| Ok(public_access(id)));

    plugins
        .expect_get_instance()
        .returning(move |_, _| Ok(Some(inst.clone())));

    plugins.expect_begin_transaction().once().returning(|_, _| {
        let mut tx = MockPluginRepositoryTransaction::new();

        tx.expect_access().returning(|id, _| Ok(public_access(id)));
        tx.expect_complete_idempotency_key()
            .once()
            .returning(|_, _, _| Ok(true));
        tx.expect_commit().once().returning(|| Ok(()));

        Ok(Box::new(tx) as Box<dyn PluginRepositoryTransaction>)
    });

    let mut executor = MockPluginExecutor::new();

    executor.expect_invoke().once().returning(move |_, _| {
        Ok(InvocationOutput {
            data: PluginData::new(serde_json::json!({ "ok": true }), 11),
            events: PluginData::new(
                vec![EmittedPluginEvent {
                    name: "thread.created".into(),
                    payload: serde_json::json!({ "id": "1" }),
                    access: PluginPolicy::Public,
                }],
                16,
            ),
        })
    });

    let mut events = MockEventBus::new();

    events.expect_publish().once().returning(|_, _| Ok(()));

    let mut acp = MockAcpEventProcessor::new();

    acp.expect_on_plugin_event()
        .once()
        .returning(move |t, inst, trig, name, payload, access| {
            assert_eq!(t, tenant_id);
            assert_eq!(inst, instance_id);
            assert_eq!(trig, user_id);
            assert_eq!(name, "thread.created");
            assert_eq!(payload, serde_json::json!({ "id": "1" }));
            assert_eq!(access, PluginPolicy::Public);

            Ok(())
        });

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    let mut idempotency = MockIdempotencyRepository::new();

    idempotency
        .expect_claim()
        .once()
        .returning(|_| Ok(ClaimOutcome::Acquired));

    let service = PluginService::new(
        plugins.clone(),
        Arc::new(idempotency),
        Arc::new(canopy_server_repositories::users::MockUserRepository::new()),
        authorization(plugins),
        Arc::new(events),
        Arc::new(acp),
        Arc::new(executor),
        PluginServiceConfig::default(),
    );

    let result = service
        .execute_rpc(
            &crate::authn::AuthenticatedPrincipal::session(tenant_id, user_id, uuid::Uuid::nil()),
            instance_id,
            RpcRequest {
                function: "create_thread".into(),
                data: serde_json::json!({}),
            },
            IdempotencyKey::generate(),
        )
        .await
        .unwrap();

    assert_eq!(result, serde_json::json!({ "ok": true }));
}

#[tokio::test]
async fn execute_rpc_replays_cached_ok_without_executing_or_emitting_events() {
    let tenant_id: TenantId = Uuid::from_u128(1).into();
    let user_id: UserId = Uuid::from_u128(5).into();
    let instance_id: PluginInstanceId = Uuid::from_u128(2).into();
    let key = IdempotencyKey::generate();
    let payload = serde_json::json!({ "title": "hello" });

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_access_path()
        .once()
        .returning(|_, _, id| Ok(public_access(id)));

    plugins
        .expect_get_instance()
        .once()
        .returning(|_, id| Ok(Some(sample_instance(id))));

    plugins.expect_begin_transaction().never();

    let mut executor = MockPluginExecutor::new();
    executor.expect_invoke().never();

    let mut events = MockEventBus::new();
    events.expect_publish().never();

    let mut acp = crate::acp::MockAcpEventProcessor::new();
    acp.expect_on_plugin_event().never();
    acp.expect_start_session().never();

    let now = Utc::now();

    let request = RpcRequest {
        function: "create".into(),
        data: payload,
    };

    let request_hash = crate::idempotency::compute_request_hash(&request).unwrap();

    let scope = IdempotencyScope {
        tenant_id,
        user_id,
        plugin_instance_id: instance_id,
        key: key.clone().into(),
    };

    let mut idempotency = MockIdempotencyRepository::new();

    idempotency.expect_claim().once().returning(move |_| {
        Ok(ClaimOutcome::Existing(IdempotencyRecord {
            scope: scope.clone(),
            request_hash: request_hash.clone(),
            status: IdempotencyStatus::Completed(IdempotencyResponse::Ok(
                serde_json::json!({ "cached": true }),
            )),
            created_at: now,
            expires_at: now + ChronoDuration::hours(24),
        }))
    });

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    let service = PluginService::new(
        plugins.clone(),
        Arc::new(idempotency),
        Arc::new(MockUserRepository::new()),
        authorization(plugins),
        Arc::new(events),
        Arc::new(acp),
        Arc::new(executor),
        PluginServiceConfig::default(),
    );

    let response = service
        .execute_rpc(
            &crate::authn::AuthenticatedPrincipal::session(tenant_id, user_id, Uuid::nil()),
            instance_id,
            request,
            key,
        )
        .await
        .unwrap();

    assert_eq!(response, serde_json::json!({ "cached": true }));
}

#[tokio::test]
async fn execute_rpc_replays_cached_plugin_error_without_executing() {
    let tenant_id: TenantId = Uuid::from_u128(1).into();
    let user_id: UserId = Uuid::from_u128(5).into();
    let instance_id: PluginInstanceId = Uuid::from_u128(2).into();
    let key = IdempotencyKey::generate();
    let payload = serde_json::json!({ "title": "hello" });

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_access_path()
        .once()
        .returning(|_, _, id| Ok(public_access(id)));

    plugins
        .expect_get_instance()
        .once()
        .returning(|_, id| Ok(Some(sample_instance(id))));

    plugins.expect_begin_transaction().never();

    let mut executor = MockPluginExecutor::new();
    executor.expect_invoke().never();

    let now = Utc::now();

    let request = RpcRequest {
        function: "create".into(),
        data: payload,
    };

    let request_hash = crate::idempotency::compute_request_hash(&request).unwrap();

    let scope = IdempotencyScope {
        tenant_id,
        user_id,
        plugin_instance_id: instance_id,
        key: key.clone().into(),
    };

    let mut idempotency = MockIdempotencyRepository::new();

    idempotency.expect_claim().once().returning(move |_| {
        Ok(ClaimOutcome::Existing(IdempotencyRecord {
            scope: scope.clone(),
            request_hash: request_hash.clone(),
            status: IdempotencyStatus::Completed(IdempotencyResponse::Error(
                serde_json::to_value(PluginStatus::new(RpcCode::Conflict, "already exists"))
                    .unwrap(),
            )),
            created_at: now,
            expires_at: now + ChronoDuration::hours(24),
        }))
    });

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    let service = PluginService::new(
        plugins.clone(),
        Arc::new(idempotency),
        Arc::new(MockUserRepository::new()),
        authorization(plugins),
        Arc::new(MockEventBus::new()),
        Arc::new(crate::acp::MockAcpEventProcessor::new()),
        Arc::new(executor),
        PluginServiceConfig::default(),
    );

    let error = service
        .execute_rpc(
            &crate::authn::AuthenticatedPrincipal::session(tenant_id, user_id, Uuid::nil()),
            instance_id,
            request,
            key,
        )
        .await
        .unwrap_err();

    assert!(matches!(
        error,
        PluginServiceError::PluginError(PluginStatus {
            code: RpcCode::Conflict,
            ..
        })
    ));
}

#[tokio::test]
async fn execute_rpc_returns_conflict_when_idempotency_key_is_in_flight() {
    let tenant_id: TenantId = Uuid::from_u128(1).into();
    let user_id: UserId = Uuid::from_u128(5).into();
    let instance_id: PluginInstanceId = Uuid::from_u128(2).into();
    let key = IdempotencyKey::generate();
    let payload = serde_json::json!({ "title": "hello" });

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_access_path()
        .once()
        .returning(|_, _, id| Ok(public_access(id)));

    plugins
        .expect_get_instance()
        .once()
        .returning(|_, id| Ok(Some(sample_instance(id))));

    plugins.expect_begin_transaction().never();

    let mut executor = MockPluginExecutor::new();
    executor.expect_invoke().never();

    let now = Utc::now();

    let request = RpcRequest {
        function: "create".into(),
        data: payload,
    };

    let request_hash = crate::idempotency::compute_request_hash(&request).unwrap();

    let scope = IdempotencyScope {
        tenant_id,
        user_id,
        plugin_instance_id: instance_id,
        key: key.clone().into(),
    };

    let mut idempotency = MockIdempotencyRepository::new();

    idempotency.expect_claim().once().returning(move |_| {
        Ok(ClaimOutcome::Existing(IdempotencyRecord {
            scope: scope.clone(),
            request_hash: request_hash.clone(),
            status: IdempotencyStatus::Processing {
                lease_token: Uuid::new_v4(),
                locked_until: now + ChronoDuration::seconds(30),
            },
            created_at: now,
            expires_at: now + ChronoDuration::hours(24),
        }))
    });

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    let service = PluginService::new(
        plugins.clone(),
        Arc::new(idempotency),
        Arc::new(MockUserRepository::new()),
        authorization(plugins),
        Arc::new(MockEventBus::new()),
        Arc::new(crate::acp::MockAcpEventProcessor::new()),
        Arc::new(executor),
        PluginServiceConfig::default(),
    );

    let error = service
        .execute_rpc(
            &crate::authn::AuthenticatedPrincipal::session(tenant_id, user_id, Uuid::nil()),
            instance_id,
            request,
            key,
        )
        .await
        .unwrap_err();

    assert!(matches!(error, PluginServiceError::IdempotencyConflict));
}

#[tokio::test]
async fn execute_rpc_returns_key_mismatch_for_different_payload() {
    let tenant_id: TenantId = Uuid::from_u128(1).into();
    let user_id: UserId = Uuid::from_u128(5).into();
    let instance_id: PluginInstanceId = Uuid::from_u128(2).into();
    let key = IdempotencyKey::generate();

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_access_path()
        .once()
        .returning(|_, _, id| Ok(public_access(id)));

    plugins
        .expect_get_instance()
        .once()
        .returning(|_, id| Ok(Some(sample_instance(id))));

    plugins.expect_begin_transaction().never();

    let mut executor = MockPluginExecutor::new();
    executor.expect_invoke().never();

    let now = Utc::now();

    let request_hash = crate::idempotency::compute_request_hash(&RpcRequest {
        function: "create".into(),
        data: serde_json::json!({ "title": "other" }),
    })
    .unwrap();

    let scope = IdempotencyScope {
        tenant_id,
        user_id,
        plugin_instance_id: instance_id,
        key: key.clone().into(),
    };

    let mut idempotency = MockIdempotencyRepository::new();

    idempotency.expect_claim().once().returning(move |_| {
        Ok(ClaimOutcome::Existing(IdempotencyRecord {
            scope: scope.clone(),
            request_hash: request_hash.clone(),
            status: IdempotencyStatus::Completed(IdempotencyResponse::Ok(serde_json::json!({}))),
            created_at: now,
            expires_at: now + ChronoDuration::hours(24),
        }))
    });

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    let service = PluginService::new(
        plugins.clone(),
        Arc::new(idempotency),
        Arc::new(MockUserRepository::new()),
        authorization(plugins),
        Arc::new(MockEventBus::new()),
        Arc::new(crate::acp::MockAcpEventProcessor::new()),
        Arc::new(executor),
        PluginServiceConfig::default(),
    );

    let error = service
        .execute_rpc(
            &crate::authn::AuthenticatedPrincipal::session(tenant_id, user_id, Uuid::nil()),
            instance_id,
            RpcRequest {
                function: "create".into(),
                data: serde_json::json!({ "title": "hello" }),
            },
            key,
        )
        .await
        .unwrap_err();

    assert!(matches!(error, PluginServiceError::IdempotencyKeyMismatch));
}
