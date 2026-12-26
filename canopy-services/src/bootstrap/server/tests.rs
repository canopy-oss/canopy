use std::{path::PathBuf, sync::Arc};

use canopy_protocol::{JsonObject, PluginName, TenantId, UserId};
use canopy_server_repositories::{
    tenant::{AuthConfig, MockTenantRepository, NewTenant, Tenant, TenantOidcConfig},
    users::{HumanDetails, MockUserRepository, User, UserDetails, UserKind, UserRole, UserStatus},
};
use chrono::Utc;
use uuid::Uuid;

use super::*;
use crate::authn::oauth::MockOAuthServer;

fn owner_identity() -> BootstrapOwnerIdentity {
    BootstrapOwnerIdentity {
        display_name: "Alice".into(),
        email: "alice@localhost".into(),
    }
}

fn sample_tenant(id: u128, slug: &str, auth: AuthConfig) -> Tenant {
    Tenant {
        id: TenantId::from(Uuid::from_u128(id)),
        slug: slug.parse().unwrap(),
        auth,
        root_plugin_instance: Uuid::from_u128(100 + id).into(),
    }
}

fn sample_human(id: u128) -> User {
    User {
        id: UserId::from(Uuid::from_u128(id)),
        display_name: "Alice".into(),
        status: UserStatus::Active,
        role: UserRole::Owner,
        revision: 1,
        details: UserDetails::Human(HumanDetails {
            email: "alice@localhost".into(),
            email_verified: true,
        }),
        created_at: Utc::now(),
    }
}

fn sample_setup_link(slug: &str) -> IssuedPasskeySetupLink {
    IssuedPasskeySetupLink {
        tenant_slug: slug.parse().unwrap(),
        display_name: "Alice".into(),
        url: format!("http://localhost:3000/auth/passkey/setup?token=tok-{slug}"),
        expires_at: Utc::now(),
    }
}

fn oauth_expecting_first_party_clients() -> MockOAuthServer {
    let mut oauth = MockOAuthServer::new();

    oauth
        .expect_register_client()
        .times(3)
        .returning(|_| Ok(()));

    oauth
}

#[tokio::test]
async fn static_tenants_bootstraps_passkey_owners_and_issues_setup_links_when_requested() {
    let oauth = oauth_expecting_first_party_clients();
    let mut plugins = MockDefaultPluginSyncer::new();
    let archive = PathBuf::from("/plugins/workspace.tgz");
    let expected_archive = archive.clone();

    plugins
        .expect_sync_default_plugins()
        .once()
        .withf(move |archives| archives == std::slice::from_ref(&expected_archive))
        .returning(|_| Ok(Vec::new()));

    let default_tenant = sample_tenant(1, "default", AuthConfig::Passkey);
    let acme_tenant = sample_tenant(
        2,
        "acme",
        AuthConfig::Oidc(TenantOidcConfig {
            issuer_url: "https://idp.example".into(),
            client_id: "canopy".into(),
            client_secret: "secret".into(),
            redirect_uri: "https://canopy.example/t/acme/api/auth/callback".into(),
            max_age_seconds: None,
        }),
    );

    let default_id = default_tenant.id;
    let returned_tenants = vec![default_tenant, acme_tenant];
    let mut tenants = MockTenantBootstrapper::new();

    tenants
        .expect_ensure_tenants()
        .once()
        .returning(move |specs| {
            assert_eq!(specs.len(), 2);

            Ok(returned_tenants.clone())
        });

    let mut users = MockUserRepository::new();

    users
        .expect_list()
        .once()
        .withf(move |tid, kind| *tid == default_id && *kind == Some(UserKind::Human))
        .returning(|_, _| Ok(Vec::new()));

    users
        .expect_create()
        .once()
        .withf(move |tid, new_user| {
            *tid == default_id
                && new_user.display_name == "Alice"
                && new_user.role == UserRole::Owner
                && matches!(
                    &new_user.details,
                    UserDetails::Human(details)
                        if details.email == "alice@localhost" && details.email_verified
                )
        })
        .returning(|_, _| Ok(sample_human(10)));

    let mut passkeys = MockPasskeyBootstrapper::new();

    passkeys
        .expect_has_any_passkeys()
        .once()
        .withf(move |tid| *tid == default_id)
        .returning(|_| Ok(false));

    passkeys
        .expect_create_setup_link_for_tenant()
        .once()
        .withf(|slug| slug.as_ref() == "default")
        .returning(|_| Ok(sample_setup_link("default")));

    let service = ServerBootstrapService::new(
        Arc::new(oauth),
        Arc::new(MockTenantRepository::new()),
        Arc::new(users),
        Arc::new(plugins),
        Arc::new(tenants),
        Arc::new(passkeys),
    );

    let root_plugin: PluginName = "@canopy/plugin-workspace".parse().unwrap();

    let report = service
        .bootstrap(ServerBootstrapRequest {
            default_plugin_archives: vec![archive],
            tenants: BootstrapTenantStrategy::Static(vec![
                EnsureTenant {
                    tenant: NewTenant {
                        slug: "default".parse().unwrap(),
                        auth: AuthConfig::Passkey,
                    },
                    root_plugin: root_plugin.clone(),
                    root_config: JsonObject::new(),
                },
                EnsureTenant {
                    tenant: NewTenant {
                        slug: "acme".parse().unwrap(),
                        auth: AuthConfig::Disabled,
                    },
                    root_plugin,
                    root_config: JsonObject::new(),
                },
            ]),
            owner_identity: owner_identity(),
            issue_setup_links: true,
        })
        .await
        .unwrap();

    assert_eq!(report.pending_passkey_setup_links.len(), 1);
    assert_eq!(
        report.pending_passkey_setup_links[0].tenant_slug.as_ref(),
        "default"
    );
}

#[tokio::test]
async fn zeroconf_local_creates_default_tenant_when_empty_and_respects_issue_setup_links() {
    let oauth = oauth_expecting_first_party_clients();
    let mut plugins = MockDefaultPluginSyncer::new();

    plugins
        .expect_sync_default_plugins()
        .once()
        .returning(|_| Ok(Vec::new()));

    let mut tenant_repo = MockTenantRepository::new();

    tenant_repo
        .expect_list()
        .once()
        .returning(|| Ok(Vec::new()));

    let created_tenant = sample_tenant(1, "default", AuthConfig::Passkey);
    let created_id = created_tenant.id;
    let mut tenants = MockTenantBootstrapper::new();

    tenants
        .expect_create_tenant()
        .once()
        .withf(|spec| {
            spec.tenant.slug.as_ref() == "default"
                && matches!(spec.tenant.auth, AuthConfig::Passkey)
                && spec.root_plugin.as_str() == "@canopy/plugin-workspace"
        })
        .returning(move |_| Ok(created_tenant.clone()));

    let mut users = MockUserRepository::new();

    users
        .expect_list()
        .once()
        .withf(move |tid, kind| *tid == created_id && *kind == Some(UserKind::Human))
        .returning(|_, _| Ok(Vec::new()));

    users
        .expect_create()
        .once()
        .returning(|_, _| Ok(sample_human(10)));

    let mut passkeys = MockPasskeyBootstrapper::new();

    passkeys.expect_has_any_passkeys().times(0);
    passkeys.expect_create_setup_link_for_tenant().times(0);

    let service = ServerBootstrapService::new(
        Arc::new(oauth),
        Arc::new(tenant_repo),
        Arc::new(users),
        Arc::new(plugins),
        Arc::new(tenants),
        Arc::new(passkeys),
    );

    let report = service
        .bootstrap(ServerBootstrapRequest {
            default_plugin_archives: Vec::new(),
            tenants: BootstrapTenantStrategy::ZeroConfLocal {
                root_plugin: "@canopy/plugin-workspace".parse().unwrap(),
                root_config: JsonObject::new(),
            },
            owner_identity: owner_identity(),
            issue_setup_links: false,
        })
        .await
        .unwrap();

    assert!(report.pending_passkey_setup_links.is_empty());
}

#[tokio::test]
async fn zeroconf_local_skips_creation_when_other_tenants_exist_and_skips_links_when_registered() {
    // Case 1: another tenant exists without `default` -> leave database untouched.
    let oauth = oauth_expecting_first_party_clients();
    let mut plugins = MockDefaultPluginSyncer::new();

    plugins
        .expect_sync_default_plugins()
        .once()
        .returning(|_| Ok(Vec::new()));

    let mut tenant_repo = MockTenantRepository::new();

    tenant_repo
        .expect_list()
        .once()
        .returning(|| Ok(vec![sample_tenant(5, "custom", AuthConfig::Disabled)]));

    let mut tenants = MockTenantBootstrapper::new();
    tenants.expect_create_tenant().times(0);

    let service = ServerBootstrapService::new(
        Arc::new(oauth),
        Arc::new(tenant_repo),
        Arc::new(MockUserRepository::new()),
        Arc::new(plugins),
        Arc::new(tenants),
        Arc::new(MockPasskeyBootstrapper::new()),
    );

    let report = service
        .bootstrap(ServerBootstrapRequest {
            default_plugin_archives: Vec::new(),
            tenants: BootstrapTenantStrategy::ZeroConfLocal {
                root_plugin: "@canopy/plugin-workspace".parse().unwrap(),
                root_config: JsonObject::new(),
            },
            owner_identity: owner_identity(),
            issue_setup_links: true,
        })
        .await
        .unwrap();

    assert!(report.pending_passkey_setup_links.is_empty());

    // Case 2: `default` already exists with human owner and registered passkey.
    let oauth = oauth_expecting_first_party_clients();
    let mut plugins = MockDefaultPluginSyncer::new();

    plugins
        .expect_sync_default_plugins()
        .once()
        .returning(|_| Ok(Vec::new()));

    let existing_default = sample_tenant(1, "default", AuthConfig::Passkey);
    let existing_id = existing_default.id;
    let mut tenant_repo = MockTenantRepository::new();

    tenant_repo
        .expect_list()
        .once()
        .returning(move || Ok(vec![existing_default.clone()]));

    let mut users = MockUserRepository::new();

    users
        .expect_list()
        .once()
        .withf(move |tid, kind| *tid == existing_id && *kind == Some(UserKind::Human))
        .returning(|_, _| Ok(vec![sample_human(10)]));

    users.expect_create().times(0);

    let mut passkeys = MockPasskeyBootstrapper::new();

    passkeys
        .expect_has_any_passkeys()
        .once()
        .withf(move |tid| *tid == existing_id)
        .returning(|_| Ok(true));

    passkeys.expect_create_setup_link_for_tenant().times(0);

    let service = ServerBootstrapService::new(
        Arc::new(oauth),
        Arc::new(tenant_repo),
        Arc::new(users),
        Arc::new(plugins),
        Arc::new(MockTenantBootstrapper::new()),
        Arc::new(passkeys),
    );

    let report = service
        .bootstrap(ServerBootstrapRequest {
            default_plugin_archives: Vec::new(),
            tenants: BootstrapTenantStrategy::ZeroConfLocal {
                root_plugin: "@canopy/plugin-workspace".parse().unwrap(),
                root_config: JsonObject::new(),
            },
            owner_identity: owner_identity(),
            issue_setup_links: true,
        })
        .await
        .unwrap();

    assert!(report.pending_passkey_setup_links.is_empty());
}

#[tokio::test]
async fn zeroconf_local_propagates_missing_root_plugin_and_recovers_from_creation_conflict() {
    let root_plugin: PluginName = "@canopy/plugin-workspace".parse().unwrap();

    // Missing root plugin propagates typed RootPluginNotFound error.
    let oauth = oauth_expecting_first_party_clients();
    let mut plugins = MockDefaultPluginSyncer::new();

    plugins
        .expect_sync_default_plugins()
        .once()
        .returning(|_| Ok(Vec::new()));

    let mut tenant_repo = MockTenantRepository::new();
    tenant_repo
        .expect_list()
        .once()
        .returning(|| Ok(Vec::new()));

    let missing_name = root_plugin.clone();
    let mut tenants = MockTenantBootstrapper::new();

    tenants
        .expect_create_tenant()
        .once()
        .returning(move |_| Err(TenantServiceError::RootPluginNotFound(missing_name.clone())));

    let service = ServerBootstrapService::new(
        Arc::new(oauth),
        Arc::new(tenant_repo),
        Arc::new(MockUserRepository::new()),
        Arc::new(plugins),
        Arc::new(tenants),
        Arc::new(MockPasskeyBootstrapper::new()),
    );

    let err = service
        .bootstrap(ServerBootstrapRequest {
            default_plugin_archives: Vec::new(),
            tenants: BootstrapTenantStrategy::ZeroConfLocal {
                root_plugin: root_plugin.clone(),
                root_config: JsonObject::new(),
            },
            owner_identity: owner_identity(),
            issue_setup_links: true,
        })
        .await
        .unwrap_err();

    assert!(matches!(
        err,
        ServerBootstrapError::RootPluginNotFound(name) if name == root_plugin
    ));

    // Concurrent creation conflict falls back to loading the winner by slug.
    let oauth = oauth_expecting_first_party_clients();
    let mut plugins = MockDefaultPluginSyncer::new();

    plugins
        .expect_sync_default_plugins()
        .once()
        .returning(|_| Ok(Vec::new()));

    let winner = sample_tenant(7, "default", AuthConfig::Passkey);
    let winner_id = winner.id;
    let mut tenant_repo = MockTenantRepository::new();

    tenant_repo
        .expect_list()
        .once()
        .returning(|| Ok(Vec::new()));

    tenant_repo
        .expect_get_by_slug()
        .once()
        .withf(|slug| slug.as_ref() == "default")
        .returning(move |_| Ok(Some(winner.clone())));

    let mut tenants = MockTenantBootstrapper::new();

    tenants
        .expect_create_tenant()
        .once()
        .returning(|_| Err(TenantServiceError::Conflict));

    let mut users = MockUserRepository::new();

    users
        .expect_list()
        .once()
        .withf(move |tid, _| *tid == winner_id)
        .returning(|_, _| Ok(vec![sample_human(11)]));

    let mut passkeys = MockPasskeyBootstrapper::new();

    passkeys
        .expect_has_any_passkeys()
        .once()
        .withf(move |tid| *tid == winner_id)
        .returning(|_| Ok(true));

    let service = ServerBootstrapService::new(
        Arc::new(oauth),
        Arc::new(tenant_repo),
        Arc::new(users),
        Arc::new(plugins),
        Arc::new(tenants),
        Arc::new(passkeys),
    );

    let report = service
        .bootstrap(ServerBootstrapRequest {
            default_plugin_archives: Vec::new(),
            tenants: BootstrapTenantStrategy::ZeroConfLocal {
                root_plugin,
                root_config: JsonObject::new(),
            },
            owner_identity: owner_identity(),
            issue_setup_links: true,
        })
        .await
        .unwrap();

    assert!(report.pending_passkey_setup_links.is_empty());
}
