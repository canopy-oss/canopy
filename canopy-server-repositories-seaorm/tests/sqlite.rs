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
        tenant::{AuthConfig, NewTenant},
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

    let tenant = common::create_tenant(
        &tenants,
        NewTenant {
            slug: "acme".parse().unwrap(),
            auth: AuthConfig::Disabled,
        },
    )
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

#[tokio::test]
async fn user_query_and_effective_policy_support_membership_search_and_pagination() {
    use std::num::NonZeroU16;

    use canopy_server_repositories::{
        plugin::{NewPluginInstance, PluginName, PluginPolicy, PluginRepository},
        tenant::{AuthConfig, NewTenant, NewUserGroup, TenantRepository},
        users::{
            AgentDetails, AgentTransportConfig, HumanDetails, NewUser, ServiceAccountDetails,
            UserDetails, UserKind, UserMembershipFilter, UserPatch, UserQuery, UserRepository,
            UserRole, UserStatus,
        },
    };
    use canopy_server_repositories_seaorm::{SeaOrmTenantRepository, SeaOrmUserRepository};

    let db = sqlite_db().await;
    let tenants = SeaOrmTenantRepository::new(db.clone());
    let users = SeaOrmUserRepository::new(db.clone());
    let plugins = SeaOrmPluginRepository::new(db.clone());

    let tenant = common::create_tenant(
        &tenants,
        NewTenant {
            slug: "acme".parse().unwrap(),
            auth: AuthConfig::Disabled,
        },
    )
    .await
    .unwrap();

    let alice = users
        .create(
            tenant.id,
            NewUser {
                display_name: "Alice".to_owned(),
                role: UserRole::Owner,
                details: UserDetails::Human(HumanDetails {
                    email: "alice@example.com".to_owned(),
                    email_verified: true,
                }),
            },
        )
        .await
        .unwrap();

    let bob = users
        .create(
            tenant.id,
            NewUser {
                display_name: "Bob".to_owned(),
                role: UserRole::Member,
                details: UserDetails::Human(HumanDetails {
                    email: "bob@example.com".to_owned(),
                    email_verified: true,
                }),
            },
        )
        .await
        .unwrap();

    let agent = users
        .create(
            tenant.id,
            NewUser {
                display_name: "Cipher Agent".to_owned(),
                role: UserRole::Member,
                details: UserDetails::Agent(AgentDetails {
                    description: Some("Reviews PRs".to_owned()),
                    system_prompt: Some("secret prompt".to_owned()),
                    transport: AgentTransportConfig::AcpStdio {
                        command: "agent".to_owned(),
                        args: vec![],
                        env: vec![("SECRET".to_owned(), "value".to_owned())],
                        mcp_token_ttl_seconds: None,
                    },
                    created_by: Some(alice.id),
                }),
            },
        )
        .await
        .unwrap();

    let svc = users
        .create(
            tenant.id,
            NewUser {
                display_name: "Deploy Bot".to_owned(),
                role: UserRole::Member,
                details: UserDetails::ServiceAccount(ServiceAccountDetails {
                    description: Some("CI deploys".to_owned()),
                    created_by: Some(alice.id),
                }),
            },
        )
        .await
        .unwrap();

    let inactive = users
        .create(
            tenant.id,
            NewUser {
                display_name: "Dormant".to_owned(),
                role: UserRole::Member,
                details: UserDetails::Human(HumanDetails {
                    email: "dormant@example.com".to_owned(),
                    email_verified: true,
                }),
            },
        )
        .await
        .unwrap();

    users
        .update(
            tenant.id,
            inactive.id,
            UserPatch {
                status: Some(UserStatus::Inactive),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    let group = tenants
        .create_group(
            tenant.id,
            alice.id,
            NewUserGroup {
                name: "bots".to_owned(),
                users: vec![agent.id],
            },
        )
        .await
        .unwrap();

    let plugin = PluginName::new("@canopy/plugin-chat").unwrap();

    let root = plugins
        .create_instance(
            tenant.id,
            alice.id,
            NewPluginInstance {
                plugin: plugin.clone(),
                parent: None,
                config: Default::default(),
                metadata: Default::default(),
            },
        )
        .await
        .unwrap();

    let restricted = plugins
        .create_instance(
            tenant.id,
            alice.id,
            NewPluginInstance {
                plugin: plugin.clone(),
                parent: Some(root.id),
                config: Default::default(),
                metadata: Default::default(),
            },
        )
        .await
        .unwrap();

    let inherited_child = plugins
        .create_instance(
            tenant.id,
            alice.id,
            NewPluginInstance {
                plugin,
                parent: Some(restricted.id),
                config: Default::default(),
                metadata: Default::default(),
            },
        )
        .await
        .unwrap();

    let mut tx = plugins
        .begin_transaction(tenant.id, alice.id)
        .await
        .unwrap();

    tx.update_access_policy(
        restricted.id,
        PluginPolicy::Membership {
            users: vec![alice.id, svc.id],
            groups: vec![group.id],
        },
    )
    .await
    .unwrap();

    tx.commit().await.unwrap();

    // Public root policy resolves to Public, and generic user query paginates all active users.
    assert_eq!(
        plugins.effective_policy(tenant.id, root.id).await.unwrap(),
        PluginPolicy::Public,
    );

    let public_page = users
        .query(
            tenant.id,
            UserQuery {
                ids: None,
                membership: None,
                search: None,
                kinds: vec![],
                include_inactive: false,
                after: None,
                limit: NonZeroU16::new(2).unwrap(),
            },
        )
        .await
        .unwrap();

    assert_eq!(public_page.users.len(), 2);
    assert_eq!(public_page.users[0].display_name, "Alice");
    assert_eq!(public_page.users[1].display_name, "Bob");
    assert!(public_page.next.is_some());

    let page_two = users
        .query(
            tenant.id,
            UserQuery {
                ids: None,
                membership: None,
                search: None,
                kinds: vec![],
                include_inactive: false,
                after: public_page.next,
                limit: NonZeroU16::new(10).unwrap(),
            },
        )
        .await
        .unwrap();

    assert_eq!(page_two.users.len(), 2);
    assert_eq!(page_two.users[0].display_name, "Cipher Agent");
    assert_eq!(page_two.users[1].display_name, "Deploy Bot");
    assert!(page_two.next.is_none());

    // Inherited child resolves the restricted ancestor's Membership policy; UserRepository::query applies it generically.
    let policy = plugins
        .effective_policy(tenant.id, inherited_child.id)
        .await
        .unwrap();

    let membership = match policy {
        PluginPolicy::Membership { users, groups } => Some(UserMembershipFilter { users, groups }),
        other => panic!("expected membership policy, got {other:?}"),
    };

    let scoped = users
        .query(
            tenant.id,
            UserQuery {
                ids: Some(vec![alice.id, bob.id, agent.id, svc.id]),
                membership: membership.clone(),
                search: None,
                kinds: vec![],
                include_inactive: true,
                after: None,
                limit: NonZeroU16::new(10).unwrap(),
            },
        )
        .await
        .unwrap();

    let scoped_ids: Vec<_> = scoped.users.iter().map(|u| u.id).collect();
    assert_eq!(scoped_ids, vec![alice.id, agent.id, svc.id]);

    // Case-insensitive search matches email as well as display name, and supports kind filter.
    let by_email = users
        .query(
            tenant.id,
            UserQuery {
                ids: None,
                membership,
                search: Some("ALICE@EXAMPLE".to_owned()),
                kinds: vec![UserKind::Human],
                include_inactive: false,
                after: None,
                limit: NonZeroU16::new(10).unwrap(),
            },
        )
        .await
        .unwrap();

    assert_eq!(by_email.users.len(), 1);
    assert_eq!(by_email.users[0].id, alice.id);
}

#[tokio::test]
async fn live_objects_contract() {
    let db = sqlite_db().await;

    common::suite::live_objects_contract(&db).await;
}

#[tokio::test]
async fn installed_plugins_contract() {
    let db = sqlite_db().await;

    common::suite::installed_plugins_contract(&db).await;
}

#[tokio::test]
async fn passkeys_contract() {
    let db = sqlite_db().await;

    common::suite::passkeys_contract(&db).await;
}
