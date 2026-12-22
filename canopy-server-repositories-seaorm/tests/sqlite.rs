mod common;

use canopy_server_repositories::{plugin::PluginInstanceId, tenant::TenantId};
#[cfg(feature = "oauth-as")]
use canopy_server_repositories_seaorm::SeaOrmOAuthRepository;
use canopy_server_repositories_seaorm::{SeaOrmPluginRepository, connect, migrate};
#[cfg(feature = "oauth-as")]
use oauth_as::storage_conformance::StorageConformance;
use sea_orm::DatabaseConnection as Db;
use uuid::Uuid;

async fn sqlite_db() -> Db {
    let db = connect("sqlite::memory:").await.unwrap();

    migrate(&db).await.unwrap();

    db
}

macro_rules! object_contract_tests {
    ($($case:ident),+ $(,)?) => { $(
        #[tokio::test]
        async fn $case() {
            let db = sqlite_db().await;
            let repo = SeaOrmPluginRepository::new(db.clone());
            let tenant_id = TenantId::from(Uuid::new_v4());
            let instance_id = PluginInstanceId::from(Uuid::new_v4());

            common::seed_instance(&db, tenant_id, instance_id).await;

            common::$case(&repo, tenant_id, instance_id).await;
        }
    )+ };
}

object_contract_tests!(
    put_and_get,
    put_updates_existing,
    query_collection,
    query_range_filter,
    object_pages,
    concurrent_upserts,
    unicode_range_order,
    delete
);

#[tokio::test]
async fn object_tenant_isolation() {
    let db = sqlite_db().await;
    let repo = SeaOrmPluginRepository::new(db.clone());
    let tenant_id = TenantId::from(Uuid::new_v4());
    let other_tenant_id = TenantId::from(Uuid::new_v4());
    let instance_id = PluginInstanceId::from(Uuid::new_v4());

    common::seed_instance(&db, tenant_id, instance_id).await;
    common::seed_instance(&db, other_tenant_id, instance_id).await;

    common::tenant_isolation(&repo, tenant_id, other_tenant_id, instance_id).await;
}

#[tokio::test]
async fn migrations_are_idempotent() {
    let db = sqlite_db().await;
    common::suite::migrations_are_idempotent(&db).await;
}

#[tokio::test]
async fn tenant_crud_and_slug_uniqueness() {
    let db = sqlite_db().await;
    common::suite::tenant_crud_and_slug_uniqueness(&db).await;
}

#[tokio::test]
async fn user_crud_identities_and_tenant_isolation() {
    let db = sqlite_db().await;
    common::suite::user_crud_identities_and_tenant_isolation(&db).await;
}

#[tokio::test]
async fn user_transactions_commit_and_rollback() {
    let db = sqlite_db().await;
    common::suite::user_transactions_commit_and_rollback(&db).await;
}

#[tokio::test]
async fn pending_login_create_and_consume_once() {
    let db = sqlite_db().await;
    common::suite::pending_login_create_and_consume_once(&db).await;
}

#[tokio::test]
async fn plugin_instances_cascade_and_transactions() {
    let db = sqlite_db().await;
    common::suite::plugin_instances_cascade_and_transactions(&db).await;
}

#[tokio::test]
async fn instance_config_and_metadata_patches() {
    let db = sqlite_db().await;

    common::suite::instance_config_and_metadata_patches(&db).await;
}

#[tokio::test]
async fn actor_metadata_and_dropped_transactions() {
    let db = sqlite_db().await;

    common::suite::actor_metadata_and_dropped_transactions(&db).await;
}

#[tokio::test]
async fn foreign_keys_and_direct_cascades() {
    let db = sqlite_db().await;

    common::suite::foreign_keys_and_direct_cascades(&db).await;
}

#[tokio::test]
async fn plugin_access() {
    let db = sqlite_db().await;

    common::suite::plugin_access(&db).await;
}

#[tokio::test]
async fn child_pages() {
    let db = sqlite_db().await;

    common::suite::child_pages(&db).await;
}

#[tokio::test]
async fn access_cascades() {
    let db = sqlite_db().await;

    common::suite::access_cascades(&db).await;
}

#[tokio::test]
async fn oauth_repository_contract() {
    let db = sqlite_db().await;

    common::suite::oauth_repository_contract(&db).await;
}

#[cfg(feature = "oauth-as")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn oauth_as_storage_conformance() {
    let violations =
        StorageConformance::new(|| async { SeaOrmOAuthRepository::new(sqlite_db().await) })
            .with_spawn(|task| {
                tokio::spawn(task);
            })
            .run()
            .await;

    assert!(violations.is_empty(), "{violations:#?}");
}

#[tokio::test]
async fn sessions() {
    let db = sqlite_db().await;

    common::suite::sessions(&db).await;
}

#[tokio::test]
async fn service_accounts_api_tokens_and_creator_deletion() {
    use canopy_server_repositories::{
        tenant::{AuthConfig, NewTenant, TenantRepository},
        users::{
            ApiScope, ApiToken, HumanDetails, McpScope, NewUser, Scope, ServiceAccountDetails,
            UserDetails, UserDetailsPatch, UserKind, UserPatch, UserRepository,
            UserRepositoryError, UserRole, UserStatus,
        },
    };
    use canopy_server_repositories_seaorm::{SeaOrmTenantRepository, SeaOrmUserRepository};
    use chrono::Utc;

    let db = sqlite_db().await;
    let tenants = SeaOrmTenantRepository::new(db.clone());
    let users = SeaOrmUserRepository::new(db);

    let tenant = tenants
        .create(NewTenant {
            slug: "acme".parse().unwrap(),
            auth: AuthConfig::Disabled,
        })
        .await
        .unwrap();

    let admin = users
        .create(
            tenant.id,
            NewUser {
                display_name: "Admin".into(),
                role: UserRole::Member,
                details: UserDetails::Human(HumanDetails {
                    email: "admin@acme.test".into(),
                    email_verified: true,
                    avatar_url: None,
                }),
            },
        )
        .await
        .unwrap();

    let sa = users
        .create(
            tenant.id,
            NewUser {
                display_name: "CI Bot".into(),
                role: UserRole::Member,
                details: UserDetails::ServiceAccount(ServiceAccountDetails {
                    description: Some("Runs builds".into()),
                    created_by: Some(admin.id),
                }),
            },
        )
        .await
        .unwrap();

    assert_eq!(sa.kind(), UserKind::ServiceAccount);
    assert_eq!(sa.email(), None);

    assert_eq!(
        sa.details,
        UserDetails::ServiceAccount(ServiceAccountDetails {
            description: Some("Runs builds".into()),
            created_by: Some(admin.id),
        })
    );

    let listed = users
        .list(tenant.id, Some(UserKind::ServiceAccount))
        .await
        .unwrap();

    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, sa.id);

    let all_users = users.list(tenant.id, None).await.unwrap();

    assert_eq!(all_users.len(), 2);

    let unchanged = users
        .update(tenant.id, sa.id, UserPatch::default())
        .await
        .unwrap();

    assert_eq!(unchanged.revision, sa.revision);

    let updated = users
        .update(
            tenant.id,
            sa.id,
            UserPatch {
                display_name: Some("Deploy Bot".into()),
                role: Some(UserRole::Admin),
                status: Some(UserStatus::Active),
                details: Some(UserDetailsPatch::ServiceAccount {
                    description: Some(None),
                }),
            },
        )
        .await
        .unwrap();

    assert_eq!(updated.revision, sa.revision + 1);
    assert_eq!(updated.display_name, "Deploy Bot");

    assert_eq!(
        updated.details,
        UserDetails::ServiceAccount(ServiceAccountDetails {
            description: None,
            created_by: Some(admin.id),
        })
    );

    assert_eq!(updated.role, UserRole::Admin);

    let profile_err = users
        .update(
            tenant.id,
            sa.id,
            UserPatch {
                display_name: Some("Nope".into()),
                details: Some(UserDetailsPatch::Human(HumanDetails {
                    email: "nope@acme.test".into(),
                    email_verified: true,
                    avatar_url: None,
                })),
                ..Default::default()
            },
        )
        .await;

    assert!(matches!(profile_err, Err(UserRepositoryError::NotFound)));

    let now = Utc::now();

    let created_token = users
        .create_api_token(ApiToken {
            id: Uuid::new_v4().into(),
            tenant_id: tenant.id,
            user_id: sa.id,
            name: "deploy-key".into(),
            token_prefix: "cnp_12345678".into(),
            token_hash: vec![1, 2, 3, 4],
            scopes: vec![Scope::Api(ApiScope::Read), Scope::Mcp(McpScope::Access)],
            expires_at: None,
            revoked_at: None,
            last_used_at: None,
            created_at: now,
            created_by: Some(admin.id),
            acp_session_id: None,
        })
        .await
        .unwrap();

    let found = users
        .find_api_token_by_hash(&[1, 2, 3, 4])
        .await
        .unwrap()
        .unwrap();

    assert_eq!(found.id, created_token.id);
    assert_eq!(
        found.scopes,
        vec![Scope::Api(ApiScope::Read), Scope::Mcp(McpScope::Access)]
    );

    users
        .touch_api_token_last_used(tenant.id, created_token.id, now)
        .await
        .unwrap();

    // Deleting the creator user must succeed and null out `created_by` on both tables.
    assert!(users.delete(tenant.id, admin.id).await.unwrap().is_some());

    let reloaded_sa = users.get(tenant.id, sa.id).await.unwrap().unwrap();

    assert_eq!(
        reloaded_sa.details,
        UserDetails::ServiceAccount(ServiceAccountDetails {
            description: None,
            created_by: None,
        })
    );

    let reloaded_token = users
        .find_api_token_by_hash(&[1, 2, 3, 4])
        .await
        .unwrap()
        .unwrap();

    assert_eq!(reloaded_token.created_by, None);
    assert!(reloaded_token.last_used_at.is_some());

    assert!(
        users
            .revoke_api_token(tenant.id, sa.id, created_token.id, now)
            .await
            .unwrap()
    );

    assert!(
        !users
            .revoke_api_token(tenant.id, sa.id, created_token.id, now)
            .await
            .unwrap()
    );

    let deleted_sa = users.delete(tenant.id, sa.id).await.unwrap();

    assert!(deleted_sa.is_some());
    assert!(
        users
            .find_api_token_by_hash(&[1, 2, 3, 4])
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn agent_users_crud_and_cascade() {
    let db = sqlite_db().await;

    common::suite::agent_users_crud_and_cascade(&db).await;
}

#[tokio::test]
async fn acp_sessions_atomic_claim_and_isolation() {
    let db = sqlite_db().await;

    common::suite::acp_sessions_atomic_claim_and_isolation(&db).await;
}

#[tokio::test]
async fn rpc_idempotency_keys_lifecycle_and_isolation() {
    let db = sqlite_db().await;

    common::suite::rpc_idempotency_keys_lifecycle_and_isolation(&db).await;
}

#[tokio::test]
async fn tasks_queue_fifo_leasing_and_cleanup() {
    let db = sqlite_db().await;

    common::suite::tasks_queue_fifo_leasing_and_cleanup(&db).await;
}
