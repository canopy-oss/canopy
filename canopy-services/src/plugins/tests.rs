use std::{io::Cursor, sync::Arc};

use canopy_protocol::{
    ApiScope, JsonObject, PluginApiManifest, PluginDigest, PluginFilePath, PluginName,
    PluginVersion, TenantId, UserId,
};
use canopy_server_repositories::{
    plugin::{
        InstalledPlugin, MockPluginRepository, MockPluginRepositoryTransaction, PluginInstance,
        PluginRepositoryError,
    },
    tenant::{AuthConfig, MockTenantRepository, Tenant},
    users::{HumanDetails, MockUserRepository, User, UserDetails, UserRole, UserStatus},
};
use chrono::Utc;
use flate2::{Compression, GzBuilder};
use tokio::io::AsyncReadExt;
use uuid::Uuid;

use crate::{
    authn::{AuthenticatedPrincipal, AuthenticationContext},
    authz::AuthorizationService,
    object_storage::{DiskObjectStorage, MockObjectStorage},
    rpc::{MockPluginDescriber, PluginData},
};

use super::{
    DEFAULT_MAX_CACHE_BYTES, DiskBackedPluginStorage, MockPluginDataCache, PluginDataCacheError,
    PluginDataService, PluginDataServiceError, PluginStorageConfig, ReadThroughPluginDataCache,
    archive::sha256_digest,
};

fn admin_principal(tenant_id: TenantId, user_id: UserId) -> AuthenticatedPrincipal {
    AuthenticatedPrincipal::session(tenant_id, user_id, Uuid::nil())
}

fn active_user(user_id: UserId, role: UserRole) -> User {
    let now = Utc::now();

    User {
        id: user_id,
        status: UserStatus::Active,
        role,
        revision: 1,
        display_name: "Alice".into(),
        details: UserDetails::Human(HumanDetails {
            email: "alice@example.test".into(),
            email_verified: true,
        }),
        created_at: now,
    }
}

fn sample_tenant(tenant_id: TenantId) -> Tenant {
    Tenant {
        id: tenant_id,
        slug: "acme".parse().unwrap(),
        auth: AuthConfig::Disabled,
        root_plugin_instance: Uuid::nil().into(),
    }
}

fn sample_npm_tgz(name: &str, version: &str, with_server: bool) -> Vec<u8> {
    let gz = GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), Compression::default());

    let mut builder = tar::Builder::new(gz);

    let pkg = format!(
        r#"{{"name":"{name}","version":"{version}","description":"Pkg desc","canopy":{{"displayName":"Display"}}}}"#
    );

    let mut entries: Vec<(&str, Vec<u8>)> = vec![
        ("package/package.json", pkg.into_bytes()),
        (
            "package/dist/files/frontend.js",
            b"export default 1;".to_vec(),
        ),
    ];

    if with_server {
        entries.push((
            "package/dist/files/server.js",
            b"export default {};".to_vec(),
        ));
    }

    for (path, bytes) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(0);
        header.set_cksum();

        builder
            .append_data(&mut header, path, Cursor::new(bytes))
            .unwrap();
    }

    builder.into_inner().unwrap().finish().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn install_stores_archive_inspects_manifest_and_upserts_catalog() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(move |_, id| Ok(Some(active_user(id, UserRole::Admin))));

    let mut tenants = MockTenantRepository::new();

    tenants
        .expect_get()
        .returning(move |id| Ok(Some(sample_tenant(id))));

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_touch_plugin_blob()
        .once()
        .returning(|_, _| Ok(()));

    plugins
        .expect_begin_transaction()
        .once()
        .returning(move |_, actor| {
            let mut tx = MockPluginRepositoryTransaction::new();

            tx.expect_get_installed_plugin()
                .once()
                .returning(|_| Ok(None));

            tx.expect_enable_default_plugin()
                .once()
                .returning(|_| Ok(()));

            tx.expect_upsert_installed_plugin()
                .once()
                .returning(move |new| {
                    assert_eq!(new.name.as_str(), "@canopy/plugin-chat");
                    assert_eq!(new.display_name.as_deref(), Some("Display"));
                    assert_eq!(new.description.as_deref(), Some("Server manifest desc"));

                    Ok(InstalledPlugin {
                        name: new.name,
                        version: new.version,
                        display_name: new.display_name,
                        description: new.description,
                        config_schema: new.config_schema,
                        digest: new.digest,
                        installed_at: Utc::now(),
                        installed_by: actor,
                    })
                });

            tx.expect_touch_plugin_blob()
                .once()
                .returning(|_, _| Ok(()));
            tx.expect_commit().once().returning(|| Ok(()));

            Ok(Box::new(tx))
        });

    let archive = sample_npm_tgz("@canopy/plugin-chat", "1.0.0", true);
    let expected_digest = sha256_digest(&archive);
    let expected_bytes = archive.clone();
    let expected_key =
        super::plugin_archive_key(&PluginStorageConfig::default().prefix, &expected_digest);

    let mut storage = MockObjectStorage::new();

    storage.expect_put().once().returning(move |key, stream| {
        assert_eq!(key, &expected_key);
        assert_eq!(stream.content_type, "application/gzip");
        assert_eq!(stream.content_length, Some(expected_bytes.len() as u64));

        let expected_bytes = expected_bytes.clone();

        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async move {
                let collected = stream.collect_bytes().await.unwrap();

                assert_eq!(collected.as_ref(), expected_bytes.as_slice());
            });
        });

        Ok(())
    });

    let mut describer = MockPluginDescriber::new();

    describer
        .expect_describe_source()
        .once()
        .returning(|script| {
            assert_eq!(script, b"export default {};");

            Ok(PluginData::new(
                Arc::new(PluginApiManifest {
                    description: Some("Server manifest desc".into()),
                    config_schema: None,
                    methods: Vec::new(),
                    events: Vec::new(),
                }),
                32,
            ))
        });

    let plugins: Arc<dyn canopy_server_repositories::plugin::PluginRepository> = Arc::new(plugins);
    let tenants: Arc<dyn canopy_server_repositories::tenant::TenantRepository> = Arc::new(tenants);
    let users: Arc<dyn canopy_server_repositories::users::UserRepository> = Arc::new(users);

    let authz = Arc::new(AuthorizationService::new(
        users,
        tenants.clone(),
        plugins.clone(),
    ));

    let service = PluginDataService::new(
        plugins,
        Arc::new(storage),
        Arc::new(MockPluginDataCache::new()),
        authz,
        Arc::new(describer),
        PluginStorageConfig::default(),
    );

    let installed = service
        .install(&admin_principal(tenant_id, user_id), Cursor::new(archive))
        .await
        .unwrap();

    assert_eq!(installed.name.as_str(), "@canopy/plugin-chat");
    assert_eq!(installed.version.as_str(), "1.0.0");
    assert_eq!(installed.digest, expected_digest);
}

#[tokio::test]
async fn install_rejects_oversized_manifest_description_without_writing_storage() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(move |_, id| Ok(Some(active_user(id, UserRole::Admin))));

    let mut tenants = MockTenantRepository::new();

    tenants
        .expect_get()
        .returning(move |id| Ok(Some(sample_tenant(id))));

    let mut plugins = MockPluginRepository::new();
    plugins.expect_touch_plugin_blob().times(0);

    let mut storage = MockObjectStorage::new();
    storage.expect_put().times(0);
    storage.expect_delete().times(0);

    let mut describer = MockPluginDescriber::new();

    describer.expect_describe_source().once().returning(|_| {
        Ok(PluginData::new(
            Arc::new(PluginApiManifest {
                description: Some("x".repeat(600)),
                config_schema: None,
                methods: Vec::new(),
                events: Vec::new(),
            }),
            650,
        ))
    });

    let plugins: Arc<dyn canopy_server_repositories::plugin::PluginRepository> = Arc::new(plugins);
    let tenants: Arc<dyn canopy_server_repositories::tenant::TenantRepository> = Arc::new(tenants);
    let users: Arc<dyn canopy_server_repositories::users::UserRepository> = Arc::new(users);

    let authz = Arc::new(AuthorizationService::new(
        users,
        tenants.clone(),
        plugins.clone(),
    ));

    let service = PluginDataService::new(
        plugins,
        Arc::new(storage),
        Arc::new(MockPluginDataCache::new()),
        authz,
        Arc::new(describer),
        PluginStorageConfig::default(),
    );

    let archive = sample_npm_tgz("@canopy/plugin-chat", "1.0.0", true);

    let err = service
        .install(&admin_principal(tenant_id, user_id), Cursor::new(archive))
        .await
        .unwrap_err();

    assert!(matches!(err, PluginDataServiceError::InvalidPackage(_)));
}

#[tokio::test]
async fn remove_rejects_plugin_still_referenced_by_instances() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(move |_, id| Ok(Some(active_user(id, UserRole::Owner))));

    let mut tenants = MockTenantRepository::new();

    tenants
        .expect_get()
        .returning(move |id| Ok(Some(sample_tenant(id))));

    let mut plugins = MockPluginRepository::new();

    plugins.expect_begin_transaction().once().returning(|_, _| {
        let mut tx = MockPluginRepositoryTransaction::new();

        tx.expect_count_instances_for_plugin()
            .once()
            .returning(|_| Ok(2));

        Ok(Box::new(tx))
    });

    let plugins: Arc<dyn canopy_server_repositories::plugin::PluginRepository> = Arc::new(plugins);
    let tenants: Arc<dyn canopy_server_repositories::tenant::TenantRepository> = Arc::new(tenants);
    let users: Arc<dyn canopy_server_repositories::users::UserRepository> = Arc::new(users);

    let authz = Arc::new(AuthorizationService::new(
        users,
        tenants.clone(),
        plugins.clone(),
    ));

    let service = PluginDataService::new(
        plugins,
        Arc::new(MockObjectStorage::new()),
        Arc::new(MockPluginDataCache::new()),
        authz,
        Arc::new(MockPluginDescriber::new()),
        PluginStorageConfig::default(),
    );

    let name = "@canopy/plugin-chat".parse().unwrap();

    let err = service
        .remove(&admin_principal(tenant_id, user_id), name)
        .await
        .unwrap_err();

    assert!(matches!(err, PluginDataServiceError::InUse));
}

#[tokio::test]
async fn set_root_plugin_replaces_previous_root_instance_atomically_in_transaction() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let old_root_id = Uuid::from_u128(50).into();
    let new_root_id = Uuid::from_u128(99).into();

    let plugin_name: PluginName = "@canopy/plugin-workspace".parse().unwrap();
    let plugin_version: PluginVersion = "1.0.0".parse().unwrap();

    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(move |_, id| Ok(Some(active_user(id, UserRole::Admin))));

    let mut tenants = MockTenantRepository::new();

    tenants
        .expect_get()
        .returning(move |id| Ok(Some(sample_tenant(id))));

    let mut plugins = MockPluginRepository::new();
    let installed_name = plugin_name.clone();
    let installed_version = plugin_version.clone();

    plugins
        .expect_begin_transaction()
        .once()
        .returning(move |tid, actor| {
            assert_eq!(tid, tenant_id);
            assert_eq!(actor, user_id);

            let mut tx = MockPluginRepositoryTransaction::new();
            let installed_name = installed_name.clone();
            let installed_version = installed_version.clone();

            tx.expect_get_root_plugin_instance()
                .once()
                .returning(move || Ok(old_root_id));

            tx.expect_get_installed_plugin().once().returning(move |_| {
                Ok(Some(InstalledPlugin {
                    name: installed_name.clone(),
                    version: installed_version.clone(),
                    display_name: Some("Workspace".into()),
                    description: None,
                    config_schema: None,
                    digest: PluginDigest::new("a".repeat(64)).unwrap(),
                    installed_at: Utc::now(),
                    installed_by: user_id,
                }))
            });

            tx.expect_create_instance().once().returning(move |new| {
                assert!(new.parent.is_none());

                Ok(PluginInstance {
                    id: new_root_id,
                    plugin: new.plugin,
                    parent: None,
                    config: new.config,
                    metadata: new.metadata,
                    created_at: Utc::now(),
                    updated_at: Utc::now(),
                    created_by: actor,
                    updated_by: actor,
                })
            });

            tx.expect_set_root_plugin_instance()
                .once()
                .withf(move |instance| *instance == new_root_id)
                .returning(|_| Ok(()));

            tx.expect_delete_instance()
                .once()
                .withf(move |id| *id == old_root_id)
                .returning(|_| Ok(None));

            tx.expect_commit().once().returning(|| Ok(()));

            Ok(Box::new(tx))
        });

    let plugins: Arc<dyn canopy_server_repositories::plugin::PluginRepository> = Arc::new(plugins);
    let tenants: Arc<dyn canopy_server_repositories::tenant::TenantRepository> = Arc::new(tenants);
    let users: Arc<dyn canopy_server_repositories::users::UserRepository> = Arc::new(users);

    let authz = Arc::new(AuthorizationService::new(users, tenants, plugins.clone()));

    let service = PluginDataService::new(
        plugins,
        Arc::new(MockObjectStorage::new()),
        Arc::new(MockPluginDataCache::new()),
        authz,
        Arc::new(MockPluginDescriber::new()),
        PluginStorageConfig::default(),
    );

    let root = service
        .set_root_plugin(
            &admin_principal(tenant_id, user_id),
            plugin_name.clone(),
            JsonObject::new(),
        )
        .await
        .unwrap();

    assert_eq!(root.instance_id, new_root_id);
    assert_eq!(root.name, plugin_name);
    assert_eq!(root.version, plugin_version);
}

#[tokio::test]
async fn set_root_plugin_does_not_commit_when_root_pointer_update_fails() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let new_root_id = Uuid::from_u128(99).into();

    let plugin_name: PluginName = "@canopy/plugin-workspace".parse().unwrap();
    let plugin_version: PluginVersion = "1.0.0".parse().unwrap();

    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(move |_, id| Ok(Some(active_user(id, UserRole::Admin))));

    let mut tenants = MockTenantRepository::new();

    tenants
        .expect_get()
        .returning(move |id| Ok(Some(sample_tenant(id))));

    let mut plugins = MockPluginRepository::new();
    let installed_name = plugin_name.clone();
    let installed_version = plugin_version.clone();

    plugins
        .expect_begin_transaction()
        .once()
        .returning(move |_, actor| {
            let mut tx = MockPluginRepositoryTransaction::new();
            let installed_name = installed_name.clone();
            let installed_version = installed_version.clone();

            tx.expect_get_root_plugin_instance()
                .once()
                .returning(|| Ok(Uuid::from_u128(88).into()));

            tx.expect_get_installed_plugin().once().returning(move |_| {
                Ok(Some(InstalledPlugin {
                    name: installed_name.clone(),
                    version: installed_version.clone(),
                    display_name: None,
                    description: None,
                    config_schema: None,
                    digest: PluginDigest::new("a".repeat(64)).unwrap(),
                    installed_at: Utc::now(),
                    installed_by: user_id,
                }))
            });

            tx.expect_create_instance().once().returning(move |new| {
                Ok(PluginInstance {
                    id: new_root_id,
                    plugin: new.plugin,
                    parent: None,
                    config: new.config,
                    metadata: new.metadata,
                    created_at: Utc::now(),
                    updated_at: Utc::now(),
                    created_by: actor,
                    updated_by: actor,
                })
            });

            tx.expect_set_root_plugin_instance()
                .once()
                .returning(|_| Err(PluginRepositoryError::EngineError(anyhow::anyhow!("boom"))));

            tx.expect_commit().times(0);

            Ok(Box::new(tx))
        });

    let plugins: Arc<dyn canopy_server_repositories::plugin::PluginRepository> = Arc::new(plugins);
    let tenants: Arc<dyn canopy_server_repositories::tenant::TenantRepository> = Arc::new(tenants);
    let users: Arc<dyn canopy_server_repositories::users::UserRepository> = Arc::new(users);

    let authz = Arc::new(AuthorizationService::new(users, tenants, plugins.clone()));

    let service = PluginDataService::new(
        plugins,
        Arc::new(MockObjectStorage::new()),
        Arc::new(MockPluginDataCache::new()),
        authz,
        Arc::new(MockPluginDescriber::new()),
        PluginStorageConfig::default(),
    );

    let err = service
        .set_root_plugin(
            &admin_principal(tenant_id, user_id),
            plugin_name,
            JsonObject::new(),
        )
        .await
        .unwrap_err();

    assert!(matches!(err, PluginDataServiceError::Internal(_)));
}

#[tokio::test]
async fn install_rejects_non_admin_member() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(move |_, id| Ok(Some(active_user(id, UserRole::Member))));

    let mut tenants = MockTenantRepository::new();

    tenants
        .expect_get()
        .returning(move |id| Ok(Some(sample_tenant(id))));

    let plugins: Arc<dyn canopy_server_repositories::plugin::PluginRepository> =
        Arc::new(MockPluginRepository::new());

    let tenants: Arc<dyn canopy_server_repositories::tenant::TenantRepository> = Arc::new(tenants);
    let users: Arc<dyn canopy_server_repositories::users::UserRepository> = Arc::new(users);

    let authz = Arc::new(AuthorizationService::new(
        users,
        tenants.clone(),
        plugins.clone(),
    ));

    let service = PluginDataService::new(
        plugins,
        Arc::new(MockObjectStorage::new()),
        Arc::new(MockPluginDataCache::new()),
        authz,
        Arc::new(MockPluginDescriber::new()),
        PluginStorageConfig::default(),
    );

    let principal = AuthenticatedPrincipal::session(tenant_id, user_id, Uuid::nil());

    let err = service
        .install(
            &principal,
            Cursor::new(sample_npm_tgz("demo", "1.0.0", false)),
        )
        .await
        .unwrap_err();

    assert!(matches!(err, PluginDataServiceError::Forbidden));
}

#[tokio::test]
async fn file_authorizes_member_streams_cached_asset_and_blocks_server_modules() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let digest = PluginDigest::new("e".repeat(64)).unwrap();
    let expected_digest = digest.clone();
    let name: PluginName = "@canopy/plugin-chat".parse().unwrap();
    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(move |_, id| Ok(Some(active_user(id, UserRole::Member))));

    let mut tenants = MockTenantRepository::new();

    tenants
        .expect_get()
        .returning(move |id| Ok(Some(sample_tenant(id))));

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_get_installed_plugin()
        .once()
        .returning(move |_, plugin_name| {
            Ok(Some(InstalledPlugin {
                name: plugin_name.clone(),
                version: "1.0.0".parse().unwrap(),
                display_name: None,
                description: None,
                config_schema: None,
                digest: expected_digest.clone(),
                installed_at: Utc::now(),
                installed_by: user_id,
            }))
        });

    let cache_digest = digest.clone();
    let mut cache = MockPluginDataCache::new();

    cache.expect_open().once().returning(move |d, path| {
        assert_eq!(d, &cache_digest);
        assert_eq!(path, &PluginFilePath::frontend_script());

        Ok(Some(Box::new(Cursor::new(b"console.log('ok');".to_vec()))))
    });

    let plugins: Arc<dyn canopy_server_repositories::plugin::PluginRepository> = Arc::new(plugins);
    let tenants: Arc<dyn canopy_server_repositories::tenant::TenantRepository> = Arc::new(tenants);
    let users: Arc<dyn canopy_server_repositories::users::UserRepository> = Arc::new(users);

    let authz = Arc::new(AuthorizationService::new(
        users,
        tenants.clone(),
        plugins.clone(),
    ));

    let service = PluginDataService::new(
        plugins,
        Arc::new(MockObjectStorage::new()),
        Arc::new(cache),
        authz,
        Arc::new(MockPluginDescriber::new()),
        PluginStorageConfig::default(),
    );

    let member = AuthenticatedPrincipal::session(tenant_id, user_id, Uuid::nil());

    let mut asset = service
        .file(&member, &name, &PluginFilePath::frontend_script())
        .await
        .unwrap();

    let mut content = String::new();
    asset.body.read_to_string(&mut content).await.unwrap();

    assert_eq!(content, "console.log('ok');");
    assert_eq!(asset.etag, format!("\"{}\"", digest.as_str()));
    assert_eq!(asset.cache_control, "private, no-cache");

    let blocked = service
        .file(&member, &name, &PluginFilePath::server_module())
        .await
        .err()
        .unwrap();

    assert!(matches!(blocked, PluginDataServiceError::NotFound));
}

#[tokio::test]
async fn file_enforces_authorization_scope_and_maps_unavailable_cache_to_not_found() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let digest = PluginDigest::new("f".repeat(64)).unwrap();
    let expected_digest = digest.clone();
    let name: PluginName = "@canopy/plugin-chat".parse().unwrap();
    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(move |_, id| Ok(Some(active_user(id, UserRole::Member))));

    let mut tenants = MockTenantRepository::new();

    tenants
        .expect_get()
        .returning(move |id| Ok(Some(sample_tenant(id))));

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_get_installed_plugin()
        .once()
        .returning(move |_, plugin_name| {
            Ok(Some(InstalledPlugin {
                name: plugin_name.clone(),
                version: "1.0.0".parse().unwrap(),
                display_name: None,
                description: None,
                config_schema: None,
                digest: expected_digest.clone(),
                installed_at: Utc::now(),
                installed_by: user_id,
            }))
        });

    let mut cache = MockPluginDataCache::new();

    cache
        .expect_open()
        .once()
        .returning(|_, _| Err(PluginDataCacheError::PluginUnavailable));

    let plugins: Arc<dyn canopy_server_repositories::plugin::PluginRepository> = Arc::new(plugins);
    let tenants: Arc<dyn canopy_server_repositories::tenant::TenantRepository> = Arc::new(tenants);
    let users: Arc<dyn canopy_server_repositories::users::UserRepository> = Arc::new(users);

    let authz = Arc::new(AuthorizationService::new(
        users,
        tenants.clone(),
        plugins.clone(),
    ));

    let service = PluginDataService::new(
        plugins,
        Arc::new(MockObjectStorage::new()),
        Arc::new(cache),
        authz,
        Arc::new(MockPluginDescriber::new()),
        PluginStorageConfig::default(),
    );

    let no_read_scope = AuthenticatedPrincipal {
        tenant_id,
        user_id,
        authentication: AuthenticationContext::OAuth {
            client_id: oauth_as::ClientId::new("canopy-cli"),
            scopes: oauth_as::ScopeSet::parse("mcp:access").unwrap(),
            family_id: None,
            token_id: "tok".into(),
        },
    };

    let denied = service
        .file(&no_read_scope, &name, &PluginFilePath::frontend_script())
        .await
        .err()
        .unwrap();

    assert!(matches!(
        denied,
        PluginDataServiceError::InsufficientScope(ApiScope::Read)
    ));

    let member = AuthenticatedPrincipal::session(tenant_id, user_id, Uuid::nil());

    let unavailable = service
        .file(&member, &name, &PluginFilePath::frontend_script())
        .await
        .err()
        .unwrap();

    assert!(matches!(unavailable, PluginDataServiceError::NotFound));
}

#[tokio::test]
async fn remove_disables_unused_default_plugin_and_enable_default_restores_it() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let plugin_name: PluginName = "@canopy/plugin-todo".parse().unwrap();
    let default_digest = PluginDigest::new("d".repeat(64)).unwrap();

    let default_record = InstalledPlugin {
        name: plugin_name.clone(),
        version: "1.0.0".parse().unwrap(),
        display_name: Some("Todo".into()),
        description: None,
        config_schema: None,
        digest: default_digest.clone(),
        installed_at: Utc::now(),
        installed_by: Uuid::nil().into(),
    };

    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(move |_, id| Ok(Some(active_user(id, UserRole::Admin))));

    let mut tenants = MockTenantRepository::new();

    tenants
        .expect_get()
        .returning(move |id| Ok(Some(sample_tenant(id))));

    let mut plugins = MockPluginRepository::new();
    let default_for_remove = default_record.clone();
    let default_for_enable = default_record.clone();

    plugins
        .expect_begin_transaction()
        .once()
        .returning(move |_, _| {
            let mut tx = MockPluginRepositoryTransaction::new();
            let default_a = default_for_remove.clone();
            let default_b = default_for_remove.clone();

            tx.expect_count_instances_for_plugin()
                .once()
                .returning(|_| Ok(0));

            tx.expect_get_installed_plugin()
                .once()
                .returning(move |_| Ok(Some(default_a.clone())));

            tx.expect_delete_installed_plugin()
                .once()
                .returning(|_| Ok(None));

            tx.expect_get_default_plugin()
                .once()
                .returning(move |_| Ok(Some(default_b.clone())));

            tx.expect_disable_default_plugin()
                .once()
                .returning(|_| Ok(()));

            tx.expect_commit().once().returning(|| Ok(()));

            Ok(Box::new(tx))
        });

    plugins
        .expect_begin_transaction()
        .once()
        .returning(move |_, _| {
            let mut tx = MockPluginRepositoryTransaction::new();
            let default_a = default_for_enable.clone();

            tx.expect_get_default_plugin()
                .once()
                .returning(move |_| Ok(Some(default_a.clone())));

            tx.expect_enable_default_plugin()
                .once()
                .returning(|_| Ok(()));

            tx.expect_delete_installed_plugin()
                .once()
                .returning(|_| Ok(None));

            tx.expect_commit().once().returning(|| Ok(()));

            Ok(Box::new(tx))
        });

    let plugins: Arc<dyn canopy_server_repositories::plugin::PluginRepository> = Arc::new(plugins);
    let tenants: Arc<dyn canopy_server_repositories::tenant::TenantRepository> = Arc::new(tenants);
    let users: Arc<dyn canopy_server_repositories::users::UserRepository> = Arc::new(users);
    let authz = Arc::new(AuthorizationService::new(users, tenants, plugins.clone()));

    let service = PluginDataService::new(
        plugins,
        Arc::new(MockObjectStorage::new()),
        Arc::new(MockPluginDataCache::new()),
        authz,
        Arc::new(MockPluginDescriber::new()),
        PluginStorageConfig::default(),
    );

    let principal = admin_principal(tenant_id, user_id);

    let removed = service
        .remove(&principal, plugin_name.clone())
        .await
        .unwrap();

    assert_eq!(removed.name, plugin_name);

    let restored = service
        .enable_default(&principal, plugin_name.clone())
        .await
        .unwrap();

    assert_eq!(restored.name, plugin_name);
    assert_eq!(restored.digest, default_digest);
}

#[tokio::test(flavor = "multi_thread")]
async fn sync_default_plugins_uploads_overrides_by_name_and_skips_in_use_removals() {
    let stale_in_use: PluginName = "@canopy/plugin-stale".parse().unwrap();
    let stale_unused: PluginName = "@canopy/plugin-old".parse().unwrap();

    let mut plugins = MockPluginRepository::new();

    plugins.expect_list_default_plugins().once().returning({
        let stale_in_use = stale_in_use.clone();
        let stale_unused = stale_unused.clone();

        move || {
            Ok(vec![
                InstalledPlugin {
                    name: stale_in_use.clone(),
                    version: "1.0.0".parse().unwrap(),
                    display_name: None,
                    description: None,
                    config_schema: None,
                    digest: PluginDigest::new("1".repeat(64)).unwrap(),
                    installed_at: Utc::now(),
                    installed_by: Uuid::nil().into(),
                },
                InstalledPlugin {
                    name: stale_unused.clone(),
                    version: "1.0.0".parse().unwrap(),
                    display_name: None,
                    description: None,
                    config_schema: None,
                    digest: PluginDigest::new("2".repeat(64)).unwrap(),
                    installed_at: Utc::now(),
                    installed_by: Uuid::nil().into(),
                },
            ])
        }
    });

    plugins
        .expect_touch_plugin_blob()
        .times(3)
        .returning(|_, _| Ok(()));

    plugins
        .expect_upsert_default_plugin()
        .once()
        .returning(|new| {
            assert_eq!(new.name.as_str(), "@canopy/plugin-chat");
            assert_eq!(new.version.as_str(), "2.0.0");

            Ok(InstalledPlugin {
                name: new.name,
                version: new.version,
                display_name: new.display_name,
                description: new.description,
                config_schema: new.config_schema,
                digest: new.digest,
                installed_at: Utc::now(),
                installed_by: Uuid::nil().into(),
            })
        });

    plugins
        .expect_count_unoverridden_instances_for_default_plugin()
        .times(2)
        .returning(move |name| Ok(if *name == stale_in_use { 1 } else { 0 }));

    plugins
        .expect_delete_default_plugin()
        .once()
        .withf(move |name| *name == stale_unused)
        .returning(|name| {
            Ok(Some(InstalledPlugin {
                name: name.clone(),
                version: "1.0.0".parse().unwrap(),
                display_name: None,
                description: None,
                config_schema: None,
                digest: PluginDigest::new("2".repeat(64)).unwrap(),
                installed_at: Utc::now(),
                installed_by: Uuid::nil().into(),
            }))
        });

    let temp = tempfile::tempdir().unwrap();
    let v1_bytes = sample_npm_tgz("@canopy/plugin-chat", "1.0.0", false);
    let v2_bytes = sample_npm_tgz("@canopy/plugin-chat", "2.0.0", false);
    let v2_digest = sha256_digest(&v2_bytes);
    let v1_path = temp.path().join("chat-1.0.0.tgz");
    let v2_path = temp.path().join("chat-2.0.0.tgz");

    std::fs::write(&v1_path, &v1_bytes).unwrap();
    std::fs::write(&v2_path, &v2_bytes).unwrap();

    let expected_v2 = v2_bytes.clone();
    let mut storage = MockObjectStorage::new();

    storage.expect_put().once().returning(move |_, stream| {
        assert_eq!(stream.content_length, Some(expected_v2.len() as u64));

        let expected_v2 = expected_v2.clone();

        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async move {
                let collected = stream.collect_bytes().await.unwrap();

                assert_eq!(collected.as_ref(), expected_v2.as_slice());
            });
        });

        Ok(())
    });

    let plugins: Arc<dyn canopy_server_repositories::plugin::PluginRepository> = Arc::new(plugins);

    let authz = Arc::new(AuthorizationService::new(
        Arc::new(MockUserRepository::new()),
        Arc::new(MockTenantRepository::new()),
        plugins.clone(),
    ));

    let service = PluginDataService::new(
        plugins,
        Arc::new(storage),
        Arc::new(MockPluginDataCache::new()),
        authz,
        Arc::new(MockPluginDescriber::new()),
        PluginStorageConfig::default(),
    );

    // Later archive with the same package name wins (override dir over shipped dir).
    let synced = service
        .sync_default_plugins(vec![v1_path, v2_path])
        .await
        .unwrap();

    assert_eq!(synced.len(), 1);
    assert_eq!(synced[0].version.as_str(), "2.0.0");
    assert_eq!(synced[0].digest, v2_digest);
}

#[tokio::test]
async fn install_round_trips_raw_tgz_through_disk_object_storage_and_read_through_cache() {
    let temp = tempfile::tempdir().unwrap();
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));

    let gz = GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), Compression::default());

    let mut builder = tar::Builder::new(gz);

    let entries: &[(&str, &[u8])] = &[
        (
            "package/package.json",
            br#"{"name":"@canopy/plugin-roundtrip","version":"1.2.3"}"#,
        ),
        ("package/README.md", b"# Secret docs"),
        ("package/dist/files/frontend.js", b"export const ui = 42;"),
        ("package/dist/files/server.js", b"export default {};"),
        ("package/dist/files/assets/icon.svg", b"<svg>tree</svg>"),
    ];

    for (path, bytes) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(0);
        header.set_cksum();

        builder
            .append_data(&mut header, *path, Cursor::new(bytes))
            .unwrap();
    }

    let raw_archive = builder.into_inner().unwrap().finish().unwrap();
    let expected_digest = sha256_digest(&raw_archive);
    let stored_record = Arc::new(std::sync::Mutex::new(None::<InstalledPlugin>));
    let stored_record_install = Arc::clone(&stored_record);
    let stored_record_read = Arc::clone(&stored_record);

    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(move |_, id| Ok(Some(active_user(id, UserRole::Admin))));

    let mut tenants = MockTenantRepository::new();

    tenants
        .expect_get()
        .returning(move |id| Ok(Some(sample_tenant(id))));

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_touch_plugin_blob()
        .once()
        .returning(|_, _| Ok(()));

    plugins
        .expect_begin_transaction()
        .once()
        .returning(move |_, actor| {
            let stored = Arc::clone(&stored_record_install);
            let mut tx = MockPluginRepositoryTransaction::new();

            tx.expect_get_installed_plugin().returning(|_| Ok(None));
            tx.expect_enable_default_plugin().returning(|_| Ok(()));

            tx.expect_upsert_installed_plugin().returning(move |new| {
                let record = InstalledPlugin {
                    name: new.name,
                    version: new.version,
                    display_name: new.display_name,
                    description: new.description,
                    config_schema: new.config_schema,
                    digest: new.digest,
                    installed_at: Utc::now(),
                    installed_by: actor,
                };

                *stored.lock().unwrap() = Some(record.clone());

                Ok(record)
            });

            tx.expect_touch_plugin_blob().returning(|_, _| Ok(()));
            tx.expect_commit().returning(|| Ok(()));

            Ok(Box::new(tx))
        });

    plugins
        .expect_get_installed_plugin()
        .returning(move |_, _| Ok(stored_record_read.lock().unwrap().clone()));

    let mut describer = MockPluginDescriber::new();

    describer.expect_describe_source().once().returning(|_| {
        Ok(PluginData::new(
            Arc::new(PluginApiManifest {
                description: None,
                config_schema: None,
                methods: Vec::new(),
                events: Vec::new(),
            }),
            16,
        ))
    });

    let object_storage: Arc<dyn crate::object_storage::ObjectStorage> =
        Arc::new(DiskObjectStorage::new(temp.path().join("objects")));

    let config = PluginStorageConfig::default();

    let cache: Arc<dyn super::PluginDataCache> = Arc::new(ReadThroughPluginDataCache::new(
        Arc::clone(&object_storage),
        config.prefix.clone(),
        DiskBackedPluginStorage::new(temp.path().join("cache"), DEFAULT_MAX_CACHE_BYTES),
    ));

    let plugins: Arc<dyn canopy_server_repositories::plugin::PluginRepository> = Arc::new(plugins);
    let tenants: Arc<dyn canopy_server_repositories::tenant::TenantRepository> = Arc::new(tenants);
    let users: Arc<dyn canopy_server_repositories::users::UserRepository> = Arc::new(users);

    let authz = Arc::new(AuthorizationService::new(users, tenants, plugins.clone()));

    let service = PluginDataService::new(
        plugins,
        Arc::clone(&object_storage),
        Arc::clone(&cache),
        authz,
        Arc::new(describer),
        config.clone(),
    );

    let principal = admin_principal(tenant_id, user_id);

    let installed = service
        .install(&principal, Cursor::new(raw_archive.clone()))
        .await
        .unwrap();

    assert_eq!(installed.digest, expected_digest);

    // Raw npm tarball must be stored byte-for-byte in object storage.
    let key = super::plugin_archive_key(&config.prefix, &expected_digest);
    let stored_bytes = object_storage
        .get(&key)
        .await
        .unwrap()
        .unwrap()
        .collect_bytes()
        .await
        .unwrap();

    assert_eq!(stored_bytes.as_ref(), raw_archive.as_slice());

    let name: PluginName = "@canopy/plugin-roundtrip".parse().unwrap();

    let mut frontend = service
        .file(&principal, &name, &PluginFilePath::frontend_script())
        .await
        .unwrap();

    let mut frontend_text = String::new();
    frontend
        .body
        .read_to_string(&mut frontend_text)
        .await
        .unwrap();

    assert_eq!(frontend_text, "export const ui = 42;");

    let mut icon = service
        .file(
            &principal,
            &name,
            &PluginFilePath::new("assets/icon.svg").unwrap(),
        )
        .await
        .unwrap();

    let mut icon_text = String::new();
    icon.body.read_to_string(&mut icon_text).await.unwrap();

    assert_eq!(icon_text, "<svg>tree</svg>");

    // Server module and non-dist npm files must not be servable over HTTP.
    for blocked in ["server.js", "package.json", "README.md"] {
        let err = service
            .file(&principal, &name, &PluginFilePath::new(blocked).unwrap())
            .await
            .err()
            .unwrap();

        assert!(
            matches!(err, PluginDataServiceError::NotFound),
            "expected {blocked} to be blocked"
        );
    }

    // Internal cache reads still access server.js for QuickJS execution.
    let mut server_reader = cache
        .open(&expected_digest, &PluginFilePath::server_module())
        .await
        .unwrap()
        .unwrap();

    let mut server_text = String::new();
    server_reader
        .read_to_string(&mut server_text)
        .await
        .unwrap();

    assert_eq!(server_text, "export default {};");
}
