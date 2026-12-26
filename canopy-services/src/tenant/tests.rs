use std::{collections::BTreeSet, sync::Arc};

use canopy_protocol::{ApiScope, McpScope, PluginDigest, PluginName, Scope, TenantId, UserId};
use canopy_server_repositories::{
    plugin::{InstalledPlugin, MockPluginRepository, PluginInstance},
    tenant::{
        AuthConfig, MockTenantCreationTransaction, MockTenantRepository, Tenant,
        TenantCreationTransaction, TenantOidcConfig,
    },
    users::{
        AgentDetails, AgentTransportConfig, HumanDetails, MockUserRepository,
        ServiceAccountDetails, User, UserDetails, UserKind, UserRole, UserStatus,
    },
};
use chrono::Utc;
use oauth_as::{ClientId, ScopeSet};
use uuid::Uuid;

use crate::{
    authn::{AccountVerifier, AuthenticatedPrincipal, AuthenticationContext},
    authz::AuthorizationService,
    user::{CreateApiToken, UserService},
};

use super::*;

fn tenant_id() -> TenantId {
    TenantId::from(Uuid::from_u128(1))
}

fn user_id(n: u128) -> UserId {
    UserId::from(Uuid::from_u128(n))
}

fn sample_user(id: UserId, kind: UserKind, role: UserRole, status: UserStatus) -> User {
    let now = Utc::now();

    let details = match kind {
        UserKind::Human => UserDetails::Human(HumanDetails {
            email: "admin@example.com".into(),
            email_verified: true,
        }),
        UserKind::ServiceAccount => UserDetails::ServiceAccount(ServiceAccountDetails {
            description: Some("Automation bot".into()),
            created_by: None,
        }),
        UserKind::Agent => UserDetails::Agent(AgentDetails {
            description: Some("Automation agent".into()),
            system_prompt: Some("You are helpful.".into()),
            transport: AgentTransportConfig::AcpHttp {
                endpoint_url: "https://agent.example.com/acp".into(),
                bearer_token: None,
                headers: vec![],
                mcp_token_ttl_seconds: Some(3600),
            },
            created_by: None,
        }),
    };

    User {
        id,
        display_name: "Bot".into(),
        status,
        role,
        revision: 1,
        details,
        created_at: now,
    }
}

fn enabled_tenants() -> Arc<MockTenantRepository> {
    let mut tenants = MockTenantRepository::new();

    tenants.expect_get().returning(|id| {
        Ok(Some(Tenant {
            id,
            slug: "acme".parse().unwrap(),
            root_plugin_instance: Uuid::nil().into(),
            auth: AuthConfig::Oidc(TenantOidcConfig {
                issuer_url: "https://idp.example".into(),
                client_id: "canopy".into(),
                client_secret: "secret".into(),
                redirect_uri: "https://canopy.example/api/auth/callback".into(),
                max_age_seconds: None,
            }),
        }))
    });

    Arc::new(tenants)
}

fn tenant_service(users: Arc<MockUserRepository>) -> TenantService {
    let tenants = enabled_tenants();
    let accounts = AccountVerifier::new(users.clone(), tenants.clone());
    let user_service = Arc::new(UserService::new(
        users.clone(),
        accounts,
        Arc::new(crate::token::TokenGenerator),
        Arc::new(crate::object_storage::MockObjectStorage::new()),
    ));

    let authz = Arc::new(AuthorizationService::new(
        users.clone(),
        tenants.clone(),
        Arc::new(MockPluginRepository::new()),
    ));

    TenantService::new(tenants, users, authz, user_service)
}

#[tokio::test]
async fn member_service_account_cannot_receive_admin_scoped_tokens() {
    let admin_id = user_id(10);
    let sa_id = user_id(20);

    let mut users = MockUserRepository::new();

    users.expect_get().returning(move |_, id| {
        if id == admin_id {
            Ok(Some(sample_user(
                id,
                UserKind::Human,
                UserRole::Admin,
                UserStatus::Active,
            )))
        } else if id == sa_id {
            Ok(Some(sample_user(
                id,
                UserKind::ServiceAccount,
                UserRole::Member,
                UserStatus::Active,
            )))
        } else {
            Ok(None)
        }
    });

    users.expect_create_api_token().returning(Ok);

    let service = tenant_service(Arc::new(users));
    let admin = AuthenticatedPrincipal::session(tenant_id(), admin_id, Uuid::from_u128(99));

    let forbidden = service
        .create_service_account_token(
            &admin,
            sa_id,
            CreateApiToken {
                name: "too-broad".parse().unwrap(),
                scopes: BTreeSet::from([Scope::Api(ApiScope::AdminRead)]),
                expires_at: None,
            },
        )
        .await;

    assert!(matches!(forbidden, Err(TenantServiceError::ForbiddenScope)));

    let issued = service
        .create_service_account_token(
            &admin,
            sa_id,
            CreateApiToken {
                name: "mcp-bot".parse().unwrap(),
                scopes: BTreeSet::from([Scope::Api(ApiScope::Read), Scope::Mcp(McpScope::Access)]),
                expires_at: None,
            },
        )
        .await
        .unwrap();

    assert_eq!(issued.summary.name, "mcp-bot");
    assert_eq!(issued.summary.created_by, Some(admin_id));
}

#[tokio::test]
async fn service_account_delete_refuses_human_users() {
    let admin_id = user_id(10);
    let human_id = user_id(11);

    let mut users = MockUserRepository::new();

    users.expect_get().returning(move |_, id| {
        Ok(Some(sample_user(
            id,
            UserKind::Human,
            if id == admin_id {
                UserRole::Owner
            } else {
                UserRole::Member
            },
            UserStatus::Active,
        )))
    });

    let service = tenant_service(Arc::new(users));
    let admin = AuthenticatedPrincipal::session(tenant_id(), admin_id, Uuid::from_u128(99));

    assert!(matches!(
        service.delete_service_account(&admin, human_id).await,
        Err(TenantServiceError::NotFound)
    ));
}

#[tokio::test]
async fn service_account_operations_enforce_roles_scopes_and_active_status() {
    let admin_id = user_id(10);
    let member_id = user_id(11);
    let inactive_sa_id = user_id(21);

    let mut users = MockUserRepository::new();

    users.expect_get().returning(move |_, id| {
        if id == admin_id {
            Ok(Some(sample_user(
                id,
                UserKind::Human,
                UserRole::Admin,
                UserStatus::Active,
            )))
        } else if id == member_id {
            Ok(Some(sample_user(
                id,
                UserKind::Human,
                UserRole::Member,
                UserStatus::Active,
            )))
        } else if id == inactive_sa_id {
            Ok(Some(sample_user(
                id,
                UserKind::ServiceAccount,
                UserRole::Member,
                UserStatus::Inactive,
            )))
        } else {
            Ok(None)
        }
    });

    users.expect_list().returning(move |_, _| {
        Ok(vec![sample_user(
            inactive_sa_id,
            UserKind::ServiceAccount,
            UserRole::Member,
            UserStatus::Inactive,
        )])
    });

    let service = tenant_service(Arc::new(users));

    let member = AuthenticatedPrincipal::session(tenant_id(), member_id, Uuid::from_u128(1));

    assert!(matches!(
        service.list_service_accounts(&member).await,
        Err(TenantServiceError::Forbidden)
    ));

    let narrow_oauth = AuthenticatedPrincipal {
        tenant_id: tenant_id(),
        user_id: admin_id,
        authentication: AuthenticationContext::OAuth {
            client_id: ClientId::new("canopy-cli"),
            scopes: ScopeSet::parse("api:read api:write").unwrap(),
            family_id: None,
            token_id: "tok".into(),
        },
    };

    assert!(matches!(
        service.list_service_accounts(&narrow_oauth).await,
        Err(TenantServiceError::InsufficientScope(ApiScope::AdminRead))
    ));

    let admin = AuthenticatedPrincipal::session(tenant_id(), admin_id, Uuid::from_u128(2));

    assert_eq!(
        service.list_service_accounts(&admin).await.unwrap().len(),
        1
    );

    let err = service
        .create_service_account_token(
            &admin,
            inactive_sa_id,
            CreateApiToken {
                name: "bot".parse().unwrap(),
                scopes: BTreeSet::from([Scope::Api(ApiScope::Read)]),
                expires_at: None,
            },
        )
        .await;

    assert!(matches!(
        err,
        Err(TenantServiceError::InactiveServiceAccount)
    ));
}

#[tokio::test]
async fn ensure_tenants_creates_missing_and_ignores_existing_or_concurrent_conflicts() {
    let root_plugin: PluginName = "@canopy/plugin-workspace".parse().unwrap();
    let root_instance_id = Uuid::from_u128(42).into();
    let mut tenants = MockTenantRepository::new();

    tenants
        .expect_get_by_slug()
        .withf(|slug| slug.as_ref() == "existing")
        .times(1)
        .returning(|slug| {
            Ok(Some(Tenant {
                id: tenant_id(),
                slug: slug.clone(),
                root_plugin_instance: Uuid::from_u128(10).into(),
                auth: AuthConfig::Disabled,
            }))
        });

    tenants
        .expect_get_by_slug()
        .withf(|slug| slug.as_ref() == "missing")
        .times(1)
        .returning(|_| Ok(None));

    let raced_calls = std::sync::atomic::AtomicUsize::new(0);

    tenants
        .expect_get_by_slug()
        .withf(|slug| slug.as_ref() == "raced")
        .times(2)
        .returning(move |slug| {
            if raced_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                Ok(None)
            } else {
                Ok(Some(Tenant {
                    id: TenantId::from(Uuid::from_u128(3)),
                    slug: slug.clone(),
                    root_plugin_instance: Uuid::from_u128(30).into(),
                    auth: AuthConfig::Disabled,
                }))
            }
        });

    let expected_plugin = root_plugin.clone();

    tenants
        .expect_begin_create()
        .withf(|tenant| tenant.slug.as_ref() == "missing")
        .times(1)
        .returning(move |new_tenant| {
            let mut tx = MockTenantCreationTransaction::new();
            let plugin_name = expected_plugin.clone();
            let slug = new_tenant.slug;
            let auth = new_tenant.auth;

            tx.expect_get_default_plugin()
                .once()
                .withf(move |name| *name == plugin_name)
                .returning(|name| {
                    Ok(Some(InstalledPlugin {
                        name: name.clone(),
                        version: "1.0.0".parse().unwrap(),
                        display_name: Some("Workspace".into()),
                        description: None,
                        config_schema: None,
                        digest: PluginDigest::new("a".repeat(64)).unwrap(),
                        installed_at: Utc::now(),
                        installed_by: Uuid::nil().into(),
                    }))
                });

            tx.expect_set_root_plugin_instance()
                .once()
                .returning(move |actor, new_instance| {
                    assert_eq!(actor, UserId::from(Uuid::nil()));
                    assert!(new_instance.parent.is_none());

                    Ok(PluginInstance {
                        id: root_instance_id,
                        plugin: new_instance.plugin,
                        parent: None,
                        config: new_instance.config,
                        metadata: new_instance.metadata,
                        created_at: Utc::now(),
                        updated_at: Utc::now(),
                        created_by: actor,
                        updated_by: actor,
                    })
                });

            tx.expect_commit().once().return_once(move || {
                Ok(Tenant {
                    id: TenantId::from(Uuid::from_u128(2)),
                    slug,
                    root_plugin_instance: root_instance_id,
                    auth,
                })
            });

            Ok(Box::new(tx) as Box<dyn TenantCreationTransaction>)
        });

    tenants
        .expect_begin_create()
        .withf(|tenant| tenant.slug.as_ref() == "raced")
        .times(1)
        .returning(|_| Err(TenantRepositoryError::SlugConflict));

    let tenants = Arc::new(tenants);
    let users = Arc::new(MockUserRepository::new());
    let accounts = AccountVerifier::new(users.clone(), tenants.clone());

    let user_service = Arc::new(UserService::new(
        users.clone(),
        accounts,
        Arc::new(crate::token::TokenGenerator),
        Arc::new(crate::object_storage::MockObjectStorage::new()),
    ));

    let authz = Arc::new(AuthorizationService::new(
        users.clone(),
        tenants.clone(),
        Arc::new(MockPluginRepository::new()),
    ));

    let service = TenantService::new(tenants, users, authz, user_service);

    let ensured = service
        .ensure_tenants(vec![
            EnsureTenant {
                tenant: NewTenant {
                    slug: "existing".parse().unwrap(),
                    auth: AuthConfig::Disabled,
                },
                root_plugin: root_plugin.clone(),
                root_config: JsonObject::new(),
            },
            EnsureTenant {
                tenant: NewTenant {
                    slug: "missing".parse().unwrap(),
                    auth: AuthConfig::Disabled,
                },
                root_plugin: root_plugin.clone(),
                root_config: JsonObject::new(),
            },
            EnsureTenant {
                tenant: NewTenant {
                    slug: "raced".parse().unwrap(),
                    auth: AuthConfig::Disabled,
                },
                root_plugin,
                root_config: JsonObject::new(),
            },
        ])
        .await
        .unwrap();

    let slugs: Vec<&str> = ensured.iter().map(|tenant| tenant.slug.as_ref()).collect();

    assert_eq!(slugs, vec!["existing", "missing", "raced"]);
    assert_eq!(ensured[1].root_plugin_instance, root_instance_id);
}

#[tokio::test]
async fn create_tenant_fails_without_committing_when_root_plugin_is_missing() {
    let root_plugin: PluginName = "@canopy/plugin-workspace".parse().unwrap();
    let mut tenants = MockTenantRepository::new();

    tenants.expect_begin_create().once().returning(|_| {
        let mut tx = MockTenantCreationTransaction::new();

        tx.expect_get_default_plugin()
            .once()
            .returning(|_| Ok(None));

        tx.expect_commit().times(0);

        Ok(Box::new(tx) as Box<dyn TenantCreationTransaction>)
    });

    let tenants = Arc::new(tenants);
    let users = Arc::new(MockUserRepository::new());
    let accounts = AccountVerifier::new(users.clone(), tenants.clone());

    let user_service = Arc::new(UserService::new(
        users.clone(),
        accounts,
        Arc::new(crate::token::TokenGenerator),
        Arc::new(crate::object_storage::MockObjectStorage::new()),
    ));

    let authz = Arc::new(AuthorizationService::new(
        users.clone(),
        tenants.clone(),
        Arc::new(MockPluginRepository::new()),
    ));

    let service = TenantService::new(tenants, users, authz, user_service);

    let err = service
        .create_tenant(EnsureTenant {
            tenant: NewTenant {
                slug: "acme".parse().unwrap(),
                auth: AuthConfig::Disabled,
            },
            root_plugin: root_plugin.clone(),
            root_config: JsonObject::new(),
        })
        .await
        .unwrap_err();

    assert!(matches!(
        err,
        TenantServiceError::RootPluginNotFound(name) if name == root_plugin
    ));
}
