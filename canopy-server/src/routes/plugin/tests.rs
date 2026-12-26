use std::sync::Arc;

use axum::{Extension, Router, body::Body, http::Request};
use canopy_protocol::PluginDigest;
use canopy_server_repositories::{
    plugin::{
        InstalledPlugin, MockPluginRepository, MockPluginRepositoryTransaction, PluginInstance,
    },
    tenant::{AuthConfig, MockTenantRepository, Tenant},
    users::{HumanDetails, MockUserRepository, User, UserDetails, UserRole, UserStatus},
};
use canopy_services::{
    authz::AuthorizationService,
    object_storage::MockObjectStorage,
    plugins::{MockPluginDataCache, PluginDataService, PluginStorageConfig},
    rpc::MockPluginDescriber,
};
use chrono::Utc;
use http_body_util::BodyExt;
use tower::ServiceExt;
use uuid::Uuid;

use super::*;
use crate::routes::extractors::session::tests::{cookie, scoped_tenant, verifier};

fn build_service(
    role: UserRole,
    status: UserStatus,
    plugins: MockPluginRepository,
    tenants: MockTenantRepository,
    storage: MockObjectStorage,
    cache: MockPluginDataCache,
    config: PluginStorageConfig,
) -> Arc<PluginDataService> {
    let mut users = MockUserRepository::new();

    users.expect_get().returning(move |_, id| {
        Ok(Some(User {
            id,
            status,
            role,
            revision: 1,
            display_name: "Alice".into(),
            details: UserDetails::Human(HumanDetails {
                email: "alice@example.test".into(),
                email_verified: true,
            }),
            created_at: Utc::now(),
        }))
    });

    let plugins: Arc<dyn canopy_server_repositories::plugin::PluginRepository> = Arc::new(plugins);
    let tenants: Arc<dyn canopy_server_repositories::tenant::TenantRepository> = Arc::new(tenants);
    let users: Arc<dyn canopy_server_repositories::users::UserRepository> = Arc::new(users);

    let authz = Arc::new(AuthorizationService::new(
        users,
        tenants.clone(),
        plugins.clone(),
    ));

    Arc::new(PluginDataService::new(
        plugins,
        Arc::new(storage),
        Arc::new(cache),
        authz,
        Arc::new(MockPluginDescriber::new()),
        config,
    ))
}

fn asset_app(
    role: UserRole,
    status: UserStatus,
    plugins: MockPluginRepository,
    cache: MockPluginDataCache,
    disable_cache: bool,
) -> Router {
    let service = build_service(
        role,
        status,
        plugins,
        default_tenants(),
        MockObjectStorage::new(),
        cache,
        PluginStorageConfig::default(),
    );

    router(service, disable_cache)
        .layer(Extension(verifier()))
        .layer(Extension(scoped_tenant()))
}

fn installed_record(name: &str, digest: &PluginDigest) -> InstalledPlugin {
    InstalledPlugin {
        name: name.parse().unwrap(),
        version: "1.0.0".parse().unwrap(),
        display_name: Some("Demo".into()),
        description: Some("Demo plugin".into()),
        config_schema: None,
        digest: digest.clone(),
        installed_at: Utc::now(),
        installed_by: Uuid::from_u128(2).into(),
    }
}

fn api_app(
    role: UserRole,
    plugins: MockPluginRepository,
    tenants: MockTenantRepository,
    storage: MockObjectStorage,
    config: PluginStorageConfig,
) -> Router {
    let service = build_service(
        role,
        UserStatus::Active,
        plugins,
        tenants,
        storage,
        MockPluginDataCache::new(),
        config,
    );

    let (router, _) = api_router::<Arc<PluginDataService>>().split_for_parts();

    router
        .with_state(service)
        .layer(Extension(verifier()))
        .layer(Extension(scoped_tenant()))
}

fn default_tenants() -> MockTenantRepository {
    let mut tenants = MockTenantRepository::new();

    tenants.expect_get().returning(|id| {
        Ok(Some(Tenant {
            id,
            slug: "acme".parse().unwrap(),
            auth: AuthConfig::Disabled,
            root_plugin_instance: Uuid::nil().into(),
        }))
    });

    tenants
}

#[tokio::test]
async fn streams_scoped_and_unscoped_plugin_frontend_files_with_etag_and_sandbox_headers() {
    let digest = PluginDigest::new("a".repeat(64)).unwrap();
    let expected_digest = digest.clone();
    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_get_installed_plugin()
        .returning(move |_, name| Ok(Some(installed_record(name.as_str(), &expected_digest))));

    let expected_cache_digest = digest.clone();
    let mut cache = MockPluginDataCache::new();

    cache.expect_open().returning(move |d, path| {
        assert_eq!(d, &expected_cache_digest);

        let content = match path.to_string().as_str() {
            "frontend.js" => "console.log('plugin');",
            _ => return Ok(None),
        };

        Ok(Some(Box::new(std::io::Cursor::new(
            content.as_bytes().to_vec(),
        ))))
    });

    let app = asset_app(UserRole::Member, UserStatus::Active, plugins, cache, false);
    let session = cookie(Uuid::from_u128(2));

    for uri in [
        "/plugins/@canopy/hello-world/files/frontend.js",
        "/plugins/hello-world/files/frontend.js",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::get(uri)
                    .header(header::COOKIE, &session)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK, "uri: {uri}");

        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-cache",
        );

        assert_eq!(
            response.headers()[header::ETAG],
            format!("\"{}\"", digest.as_str()),
        );

        assert_eq!(
            response.headers()[header::CONTENT_SECURITY_POLICY],
            "sandbox; default-src 'none'",
        );

        let not_modified = app
            .clone()
            .oneshot(
                Request::get(uri)
                    .header(header::COOKIE, &session)
                    .header(header::IF_NONE_MATCH, format!("\"{}\"", digest.as_str()))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(not_modified.status(), StatusCode::NOT_MODIFIED);
    }
}

#[tokio::test]
async fn requires_authentication_and_active_authorization_for_plugin_assets() {
    let app = asset_app(
        UserRole::Member,
        UserStatus::Inactive,
        MockPluginRepository::new(),
        MockPluginDataCache::new(),
        false,
    );

    let unauthenticated = app
        .clone()
        .oneshot(
            Request::get("/plugins/@canopy/hello-world/files/frontend.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);

    let inactive = app
        .oneshot(
            Request::get("/plugins/@canopy/hello-world/files/frontend.js")
                .header(header::COOKIE, cookie(Uuid::from_u128(2)))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(inactive.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn disables_plugin_frontend_cache_when_configured() {
    let digest = PluginDigest::new("b".repeat(64)).unwrap();
    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_get_installed_plugin()
        .returning(move |_, name| Ok(Some(installed_record(name.as_str(), &digest))));

    let mut cache = MockPluginDataCache::new();

    cache.expect_open().returning(|_, path| {
        let content = match path.to_string().as_str() {
            "frontend.js" => "console.log('plugin');",
            _ => return Ok(None),
        };

        Ok(Some(Box::new(std::io::Cursor::new(
            content.as_bytes().to_vec(),
        ))))
    });

    let app = asset_app(UserRole::Member, UserStatus::Active, plugins, cache, true);

    let response = app
        .oneshot(
            Request::get("/plugins/@canopy/hello-world/files/frontend.js")
                .header(header::COOKIE, cookie(Uuid::from_u128(2)))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
}

#[tokio::test]
async fn server_modules_and_invalid_plugin_identifiers_never_reach_the_cache() {
    let app = asset_app(
        UserRole::Member,
        UserStatus::Active,
        MockPluginRepository::new(),
        MockPluginDataCache::new(),
        false,
    );

    let session = cookie(Uuid::from_u128(2));

    for path in [
        "/plugins/@canopy/hello-world/files/server.js",
        "/plugins/@canopy/hello-world/files/_server/plugin.js",
        "/plugins/canopy/hello-world/files/frontend.js",
        "/plugins/@Invalid/hello-world/files/frontend.js",
        "/plugins/@canopy/hello-world/files/..%2Fsecret.txt",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::get(path)
                    .header(header::COOKIE, &session)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::NOT_FOUND, "path: {path}");
    }
}

#[tokio::test]
async fn api_install_authorizes_member_before_reading_oversized_body() {
    let app = api_app(
        UserRole::Member,
        MockPluginRepository::new(),
        default_tenants(),
        MockObjectStorage::new(),
        PluginStorageConfig {
            max_archive_bytes: 8,
            ..PluginStorageConfig::default()
        },
    );

    let response = app
        .oneshot(
            Request::post("/api/plugins")
                .header(header::COOKIE, cookie(Uuid::from_u128(2)))
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .body(Body::from(vec![0u8; 64]))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn api_install_returns_payload_too_large_and_invalid_package_reason() {
    let app = api_app(
        UserRole::Admin,
        MockPluginRepository::new(),
        default_tenants(),
        MockObjectStorage::new(),
        PluginStorageConfig {
            max_archive_bytes: 16,
            ..PluginStorageConfig::default()
        },
    );

    let too_large = app
        .clone()
        .oneshot(
            Request::post("/api/plugins")
                .header(header::COOKIE, cookie(Uuid::from_u128(2)))
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .body(Body::from(vec![0u8; 32]))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(too_large.status(), StatusCode::PAYLOAD_TOO_LARGE);

    let invalid = app
        .oneshot(
            Request::post("/api/plugins")
                .header(header::COOKIE, cookie(Uuid::from_u128(2)))
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .body(Body::from(b"not-a-tgz".to_vec()))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);

    let body = invalid.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8(body.to_vec()).unwrap();

    assert!(text.contains("Invalid plugin package:"));
}

#[tokio::test]
async fn api_list_remove_and_set_root_plugin_routes_map_service_results() {
    let digest = PluginDigest::new("c".repeat(64)).unwrap();
    let list_record = installed_record("@canopy/plugin-workspace", &digest);
    let root_record = installed_record("@canopy/plugin-workspace", &digest);
    let enable_record = installed_record("@canopy/plugin-chat", &digest);
    let root_instance_id = Uuid::from_u128(77).into();

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_list_installed_plugins()
        .once()
        .returning(move |_| Ok(vec![list_record.clone()]));

    plugins
        .expect_begin_transaction()
        .times(3)
        .returning(move |_, actor| {
            let mut tx = MockPluginRepositoryTransaction::new();
            let root_record = root_record.clone();
            let enable_record = enable_record.clone();

            tx.expect_count_instances_for_plugin().returning(|_| Ok(1));
            tx.expect_get_root_plugin_instance()
                .returning(|| Ok(Uuid::from_u128(88).into()));

            tx.expect_get_installed_plugin()
                .returning(move |_| Ok(Some(root_record.clone())));

            tx.expect_get_default_plugin()
                .returning(move |_| Ok(Some(enable_record.clone())));

            tx.expect_delete_installed_plugin().returning(|_| Ok(None));
            tx.expect_enable_default_plugin().returning(|_| Ok(()));

            tx.expect_create_instance().returning(move |new| {
                Ok(PluginInstance {
                    id: root_instance_id,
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

            tx.expect_set_root_plugin_instance().returning(|_| Ok(()));
            tx.expect_delete_instance().returning(|_| Ok(None));
            tx.expect_commit().returning(|| Ok(()));

            Ok(Box::new(tx))
        });

    let app = api_app(
        UserRole::Admin,
        plugins,
        default_tenants(),
        MockObjectStorage::new(),
        PluginStorageConfig::default(),
    );

    let session = cookie(Uuid::from_u128(2));

    let list_response = app
        .clone()
        .oneshot(
            Request::get("/api/plugins")
                .header(header::COOKIE, &session)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(list_response.status(), StatusCode::OK);

    let conflict_response = app
        .clone()
        .oneshot(
            Request::delete("/api/plugins?name=%40canopy%2Fplugin-workspace")
                .header(header::COOKIE, &session)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(conflict_response.status(), StatusCode::CONFLICT);

    let enable_response = app
        .clone()
        .oneshot(
            Request::post("/api/plugins/enable")
                .header(header::COOKIE, &session)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"name":"@canopy/plugin-chat"}"#))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(enable_response.status(), StatusCode::OK);

    let root_response = app
        .oneshot(
            Request::put("/api/tenant/root-plugin")
                .header(header::COOKIE, &session)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"name":"@canopy/plugin-workspace"}"#))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(root_response.status(), StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn api_install_streams_chunked_npm_tgz_to_object_storage_and_returns_digest() {
    let raw_archive = {
        let gz = flate2::GzBuilder::new()
            .mtime(0)
            .write(Vec::new(), flate2::Compression::default());

        let mut builder = tar::Builder::new(gz);

        let entries: &[(&str, &[u8])] = &[
            (
                "package/package.json",
                br#"{"name":"@canopy/plugin-stream","version":"1.2.0","canopy":{"displayName":"Stream"}}"#,
            ),
            ("package/README.md", b"# Kept in raw tgz"),
            ("package/dist/files/frontend.js", b"export default 99;"),
        ];

        for (path, bytes) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            header.set_mtime(0);
            header.set_cksum();

            builder
                .append_data(&mut header, *path, std::io::Cursor::new(bytes))
                .unwrap();
        }

        builder.into_inner().unwrap().finish().unwrap()
    };

    let expected_digest = canopy_services::plugins::archive::sha256_digest(&raw_archive);
    let expected_bytes = raw_archive.clone();
    let expected_key = canopy_services::plugins::plugin_archive_key(
        &PluginStorageConfig::default().prefix,
        &expected_digest,
    );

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

    let mut storage = MockObjectStorage::new();

    storage.expect_put().once().returning(move |key, stream| {
        assert_eq!(key, &expected_key);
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

    let app = api_app(
        UserRole::Admin,
        plugins,
        default_tenants(),
        storage,
        PluginStorageConfig::default(),
    );

    let chunks: Vec<Result<axum::body::Bytes, std::io::Error>> = raw_archive
        .chunks(64)
        .map(|chunk| Ok(axum::body::Bytes::copy_from_slice(chunk)))
        .collect();

    let response = app
        .oneshot(
            Request::post("/api/plugins")
                .header(header::COOKIE, cookie(Uuid::from_u128(2)))
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .body(Body::from_stream(futures_util::stream::iter(chunks)))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::CREATED);

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let parsed: InstalledPluginResponse = serde_json::from_slice(&body).unwrap();

    assert_eq!(parsed.name, "@canopy/plugin-stream");
    assert_eq!(parsed.version, "1.2.0");
    assert_eq!(parsed.digest, expected_digest.as_str());
}
