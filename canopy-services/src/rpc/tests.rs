use std::sync::Arc;

use canopy_protocol::{
    MethodDescriptor, ParameterSchema, PluginApiManifest, PluginDigest, PluginName, PluginVersion,
    rpc::{PluginStatus, RpcCode, RpcRequest},
};
use canopy_server_repositories::{
    idempotency::{
        ClaimOutcome, IdempotencyRecord, IdempotencyResponse, IdempotencyScope, IdempotencyStatus,
        MockIdempotencyRepository,
    },
    plugin::{
        AccessMode, InstalledPlugin, InstanceAccess, MockPluginRepository,
        MockPluginRepositoryTransaction, PluginInstance, PluginPolicy, PluginRepository,
        PluginRepositoryTransaction,
    },
    task::TaskId,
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
        plugin: PluginName::new("@example/plugin").unwrap(),
        parent: None,
        config: Default::default(),
        metadata: Default::default(),
        created_at: now,
        updated_at: now,
        created_by: Uuid::from_u128(5).into(),
        updated_by: Uuid::from_u128(5).into(),
    }
}

fn sample_installed(name: &PluginName) -> InstalledPlugin {
    InstalledPlugin {
        name: name.clone(),
        version: PluginVersion::new("1.0.0").unwrap(),
        display_name: Some("Example".into()),
        description: Some("Example plugin".into()),
        config_schema: None,
        digest: PluginDigest::new("a".repeat(64)).unwrap(),
        installed_at: Utc::now(),
        installed_by: Uuid::from_u128(5).into(),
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
async fn describe_instance_returns_manifest_from_describer() {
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

    plugins
        .expect_get_installed_plugin()
        .returning(|_, name| Ok(Some(sample_installed(name))));

    let mut describer = MockPluginDescriber::new();

    describer.expect_describe().once().returning(|_| {
        Ok(PluginData::new(
            Arc::new(PluginApiManifest {
                description: Some("Mocked plugin".into()),
                config_schema: None,
                methods: vec![MethodDescriptor {
                    name: "ping".into(),
                    description: Some("Health ping".into()),
                    input_schema: ParameterSchema::object(),
                }],
                events: vec![],
            }),
            128,
        ))
    });

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    let service = PluginService::new(
        plugins.clone(),
        Arc::new(MockIdempotencyRepository::new()),
        Arc::new(MockUserRepository::new()),
        authorization(plugins),
        Arc::new(MockPluginExecutor::new()),
        Arc::new(describer),
        None,
        PluginServiceConfig::default(),
    );

    let described = service
        .describe_instance(
            &crate::authn::AuthenticatedPrincipal::session(tenant_id, user_id, uuid::Uuid::nil()),
            instance_id,
        )
        .await
        .unwrap();

    assert_eq!(
        described.manifest.description.as_deref(),
        Some("Mocked plugin")
    );
    assert_eq!(described.manifest.methods[0].name, "ping");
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

    let mut describer = MockPluginDescriber::new();
    describer.expect_describe().never();

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    let service = PluginService::new(
        plugins.clone(),
        Arc::new(MockIdempotencyRepository::new()),
        Arc::new(MockUserRepository::new()),
        authorization(plugins),
        Arc::new(MockPluginExecutor::new()),
        Arc::new(describer),
        None,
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

    plugins
        .expect_get_installed_plugin()
        .returning(|_, name| Ok(Some(sample_installed(name))));

    plugins
        .expect_begin_transaction()
        .once()
        .returning(move |_, _| {
            let mut tx = MockPluginRepositoryTransaction::new();

            tx.expect_access()
                .once()
                .returning(|id, _| Ok(public_access(id)));

            tx.expect_effective_policy()
                .once()
                .returning(|_| Ok(PluginPolicy::Public));

            tx.expect_enqueue_tasks()
                .once()
                .withf(move |tasks| {
                    tasks.len() == 1
                        && tasks[0].tenant_id == tenant_id
                        && tasks[0].kind == "plugin_event"
                        && tasks[0].ordering_key.is_none()
                        && tasks[0].payload["name"] == "item.created"
                        && tasks[0].payload["access"]
                            == serde_json::to_value(PluginPolicy::Public).unwrap()
                })
                .returning(|_| Ok(vec![TaskId::new()]));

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

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    let mut idempotency = MockIdempotencyRepository::new();

    idempotency
        .expect_claim()
        .once()
        .returning(|_| Ok(ClaimOutcome::Acquired));

    let service = PluginService::new(
        plugins.clone(),
        Arc::new(idempotency),
        Arc::new(MockUserRepository::new()),
        authorization(plugins),
        Arc::new(executor),
        Arc::new(MockPluginDescriber::new()),
        None,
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

    plugins
        .expect_get_installed_plugin()
        .returning(|_, name| Ok(Some(sample_installed(name))));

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

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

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
        Arc::new(MockUserRepository::new()),
        authorization(plugins),
        Arc::new(executor),
        Arc::new(MockPluginDescriber::new()),
        None,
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

    plugins
        .expect_get_installed_plugin()
        .returning(|_, name| Ok(Some(sample_installed(name))));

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
        Arc::new(MockUserRepository::new()),
        authorization(plugins),
        Arc::new(executor),
        Arc::new(MockPluginDescriber::new()),
        None,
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
        Arc::new(MockUserRepository::new()),
        authorization(plugins),
        Arc::new(executor),
        Arc::new(MockPluginDescriber::new()),
        None,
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

    plugins
        .expect_get_installed_plugin()
        .returning(|_, name| Ok(Some(sample_installed(name))));

    plugins.expect_begin_transaction().once().returning(|_, _| {
        let mut tx = MockPluginRepositoryTransaction::new();

        tx.expect_access()
            .once()
            .returning(|id, _| Ok(public_access(id)));

        tx.expect_enqueue_tasks()
            .once()
            .returning(|_| Ok(vec![TaskId::new()]));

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
        Arc::new(MockUserRepository::new()),
        authorization(plugins),
        Arc::new(executor),
        Arc::new(MockPluginDescriber::new()),
        None,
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

    plugins
        .expect_get_installed_plugin()
        .returning(|_, name| Ok(Some(sample_installed(name))));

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
        Arc::new(MockUserRepository::new()),
        authorization(plugins),
        Arc::new(executor),
        Arc::new(MockPluginDescriber::new()),
        None,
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
async fn execute_rpc_enqueues_event_tasks_inside_transaction_before_commit() {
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

    plugins
        .expect_get_installed_plugin()
        .returning(|_, name| Ok(Some(sample_installed(name))));

    plugins
        .expect_begin_transaction()
        .once()
        .returning(move |_, _| {
            let mut tx = MockPluginRepositoryTransaction::new();

            tx.expect_access().returning(|id, _| Ok(public_access(id)));
            tx.expect_enqueue_tasks()
                .once()
                .withf(move |tasks| {
                    tasks.len() == 1
                        && tasks[0].tenant_id == tenant_id
                        && tasks[0].kind == "plugin_event"
                        && tasks[0].payload["name"] == "thread.created"
                        && tasks[0].payload["instance_id"] == serde_json::json!(instance_id)
                        && tasks[0].payload["triggered_by"] == serde_json::json!(user_id)
                })
                .returning(|_| Ok(vec![TaskId::new()]));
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

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    let mut idempotency = MockIdempotencyRepository::new();

    idempotency
        .expect_claim()
        .once()
        .returning(|_| Ok(ClaimOutcome::Acquired));

    let service = PluginService::new(
        plugins.clone(),
        Arc::new(idempotency),
        Arc::new(MockUserRepository::new()),
        authorization(plugins),
        Arc::new(executor),
        Arc::new(MockPluginDescriber::new()),
        None,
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

    plugins
        .expect_get_installed_plugin()
        .returning(|_, name| Ok(Some(sample_installed(name))));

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
        Arc::new(executor),
        Arc::new(MockPluginDescriber::new()),
        None,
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

    plugins
        .expect_get_installed_plugin()
        .returning(|_, name| Ok(Some(sample_installed(name))));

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
        Arc::new(executor),
        Arc::new(MockPluginDescriber::new()),
        None,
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

    plugins
        .expect_get_installed_plugin()
        .returning(|_, name| Ok(Some(sample_installed(name))));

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
        Arc::new(executor),
        Arc::new(MockPluginDescriber::new()),
        None,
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

    plugins
        .expect_get_installed_plugin()
        .returning(|_, name| Ok(Some(sample_installed(name))));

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
        Arc::new(executor),
        Arc::new(MockPluginDescriber::new()),
        None,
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

#[tokio::test]
async fn execute_rpc_enqueues_live_object_effect_tasks_in_transaction() {
    use canopy_live_crdt::{ContainerAddress, ContainerKind, LiveOp};
    use canopy_protocol::{LiveObjectId, LiveObjectKind};
    use canopy_server_repositories::{
        live_object::{LiveObjectRecord, LiveObjectState, LiveObjectUpdateRecord},
        task::TaskId,
    };

    use crate::{live::LiveObjectEffectTask, tasks::Task};

    let tenant_id: TenantId = Uuid::from_u128(1).into();
    let user_id: UserId = Uuid::from_u128(5).into();
    let instance_id: PluginInstanceId = Uuid::from_u128(2).into();
    let live_id: LiveObjectId = Uuid::from_u128(9).into();
    let now = Utc::now();

    let record = LiveObjectRecord {
        id: live_id,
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
    };

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_access_path()
        .once()
        .returning(|_, _, id| Ok(public_access(id)));

    plugins
        .expect_get_instance()
        .once()
        .returning(|_, id| Ok(Some(sample_instance(id))));

    plugins
        .expect_get_installed_plugin()
        .returning(|_, name| Ok(Some(sample_installed(name))));

    let rec_for_tx = record.clone();

    plugins
        .expect_begin_transaction()
        .once()
        .returning(move |_, _| {
            let mut tx = MockPluginRepositoryTransaction::new();
            let rec = rec_for_tx.clone();

            tx.expect_access()
                .once()
                .returning(|id, _| Ok(public_access(id)));

            tx.expect_load_live_object_state()
                .once()
                .returning(move |_| {
                    Ok(Some(LiveObjectState {
                        record: rec.clone(),
                        snapshot: None,
                        updates: Vec::new(),
                    }))
                });

            tx.expect_append_live_object_update()
                .once()
                .returning(move |_, bytes| {
                    Ok(LiveObjectUpdateRecord {
                        seq: 1,
                        author_id: user_id,
                        update_bytes: bytes,
                        created_at: now,
                    })
                });

            tx.expect_enqueue_tasks()
                .once()
                .withf(move |tasks| {
                    if tasks.len() != 1 {
                        return false;
                    }

                    let task = &tasks[0];

                    let decoded: LiveObjectEffectTask =
                        serde_json::from_value(task.payload.clone()).unwrap();

                    task.tenant_id == tenant_id
                        && task.kind == LiveObjectEffectTask::KIND
                        && task.ordering_key.as_deref()
                            == Some(&format!("live_object:effect:{live_id}"))
                        && matches!(
                            decoded,
                            LiveObjectEffectTask::Update {
                                live_object_id,
                                seq: 1,
                                author_id,
                                ref update_bytes,
                            } if live_object_id == live_id
                                && author_id == user_id
                                && !update_bytes.is_empty()
                        )
                })
                .returning(|_| Ok(vec![TaskId::new()]));

            tx.expect_complete_idempotency_key()
                .once()
                .returning(|_, _, _| Ok(true));

            tx.expect_commit().once().returning(|| Ok(()));

            Ok(Box::new(tx) as Box<dyn PluginRepositoryTransaction>)
        });

    let mut executor = MockPluginExecutor::new();

    executor
        .expect_invoke()
        .once()
        .returning(move |_, runtime| {
            let mutated = futures::executor::block_on(runtime.mutate_live_object(
                live_id,
                vec![LiveOp::MapSet {
                    target: ContainerAddress::root("meta", ContainerKind::Map),
                    key: "title".into(),
                    value: "Live".into(),
                }],
            ))
            .unwrap();

            assert_eq!(mutated.seq, 1);

            Ok(InvocationOutput {
                data: PluginData::new(serde_json::json!({ "seq": 1 }), 9),
                events: PluginData::new(Vec::new(), 0),
            })
        });

    let mut idempotency = MockIdempotencyRepository::new();

    idempotency
        .expect_claim()
        .once()
        .returning(|_| Ok(ClaimOutcome::Acquired));

    let wakeup = Arc::new(tokio::sync::Notify::new());
    let woken = wakeup.notified();
    tokio::pin!(woken);
    woken.as_mut().enable();

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    let service = PluginService::new(
        plugins.clone(),
        Arc::new(idempotency),
        Arc::new(MockUserRepository::new()),
        authorization(plugins),
        Arc::new(executor),
        Arc::new(MockPluginDescriber::new()),
        Some(Arc::clone(&wakeup)),
        PluginServiceConfig::default(),
    );

    let response = service
        .execute_rpc(
            &crate::authn::AuthenticatedPrincipal::session(tenant_id, user_id, Uuid::nil()),
            instance_id,
            RpcRequest {
                function: "update_title".into(),
                data: serde_json::json!({}),
            },
            IdempotencyKey::generate(),
        )
        .await
        .unwrap();

    assert_eq!(response, serde_json::json!({ "seq": 1 }));

    woken.await;
}
