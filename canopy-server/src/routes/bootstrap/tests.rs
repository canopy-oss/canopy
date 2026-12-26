use axum::http::header;
use axum::{Router, body::Body, http::Request};
use canopy_api_client::types;
use canopy_server_repositories::{
    plugin::{InstalledPlugin, MockPluginRepository, PluginInstance, PluginInstanceId},
    tenant::{AuthConfig, MockTenantRepository, Tenant, TenantId},
    users::{MockUserRepository, User, UserId, UserStatus},
};
use http_body_util::BodyExt;
use tower::ServiceExt;
use uuid::Uuid;

use super::*;
use crate::routes::extractors::session::tests::{cookie, scoped_tenant, verifier};

fn app(root: PluginInstanceId, instance_exists: bool) -> Router {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let mut tenants = MockTenantRepository::new();
    let mut users = MockUserRepository::new();
    let mut plugins = MockPluginRepository::new();

    tenants.expect_get().returning(move |id| {
        assert_eq!(id, tenant_id);

        Ok(Some(Tenant {
            id,
            slug: "test-tenant".parse().unwrap(),
            auth: AuthConfig::Disabled,
            root_plugin_instance: root,
        }))
    });

    users.expect_get().returning(move |tenant, id| {
        assert_eq!(tenant, tenant_id);
        assert_eq!(id, user_id);

        Ok(Some(User {
            id,
            display_name: "Alice Example".into(),
            status: UserStatus::Active,
            role: canopy_server_repositories::users::UserRole::Owner,
            revision: 1,
            details: canopy_server_repositories::users::UserDetails::Human(
                canopy_server_repositories::users::HumanDetails {
                    email: "alice@example.com".into(),
                    email_verified: true,
                },
            ),
            created_at: Default::default(),
        }))
    });

    if instance_exists {
        plugins.expect_get_instance().returning(move |tenant, id| {
            assert_eq!(tenant, tenant_id);
            assert_eq!(id, root);

            Ok(Some(PluginInstance {
                id,
                plugin: "@example/tasks".parse().unwrap(),
                parent: None,
                config: canopy_protocol::JsonObject::new(),
                metadata: canopy_protocol::JsonObject::new(),
                created_at: Default::default(),
                updated_at: Default::default(),
                created_by: user_id,
                updated_by: user_id,
            }))
        });

        plugins
            .expect_get_installed_plugin()
            .returning(move |tenant, name| {
                assert_eq!(tenant, tenant_id);
                assert_eq!(name.as_str(), "@example/tasks");

                Ok(Some(InstalledPlugin {
                    name: name.clone(),
                    version: "2.0.0".parse().unwrap(),
                    display_name: None,
                    description: None,
                    config_schema: None,
                    digest: canopy_protocol::PluginDigest::new("a".repeat(64)).unwrap(),
                    installed_at: Default::default(),
                    installed_by: user_id,
                }))
            });
    } else {
        plugins.expect_get_instance().returning(move |tenant, id| {
            assert_eq!(tenant, tenant_id);
            assert_eq!(id, root);

            Ok(None)
        });
    }

    let bootstrap = BootstrapService::new(Arc::new(users), Arc::new(tenants), Arc::new(plugins));

    Router::from(router())
        .layer(Extension(Arc::new(bootstrap)))
        .layer(Extension(verifier()))
        .layer(Extension(scoped_tenant()))
}

#[tokio::test]
async fn bootstrap_uses_the_signed_in_tenant() {
    let root = PluginInstanceId::from(Uuid::from_u128(3));
    let session = cookie(uuid::Uuid::from_u128(2));

    let response = app(root, true)
        .oneshot(
            Request::get("/api/client/bootstrap")
                .header(header::COOKIE, session)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let bootstrap: types::ClientBootstrap = serde_json::from_slice(&body).unwrap();

    assert_eq!(bootstrap.tenant_info.slug, "test-tenant");

    assert_eq!(
        bootstrap.root_plugin,
        types::PluginInstance {
            instance_id: root.into(),
            name: "@example/tasks".into(),
            version: "2.0.0".into(),
        },
    );
}

#[tokio::test]
async fn bootstrap_without_a_root_plugin_returns_conflict() {
    let root = PluginInstanceId::from(Uuid::from_u128(3));
    let session = cookie(uuid::Uuid::from_u128(2));

    let response = app(root, false)
        .oneshot(
            Request::get("/api/client/bootstrap")
                .header(header::COOKIE, session)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let error: types::ErrorResponse = serde_json::from_slice(&body).unwrap();

    assert_eq!(error.code, 409);
    assert_eq!(error.message, "tenant has not yet been configured");
}

#[tokio::test]
async fn anonymous_bootstrap_returns_json() {
    let root = PluginInstanceId::from(Uuid::from_u128(3));

    let response = app(root, false)
        .oneshot(
            Request::get("/api/client/bootstrap")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let error: types::ErrorResponse = serde_json::from_slice(&body).unwrap();

    assert_eq!(error.code, 401);
    assert_eq!(error.message, "Authentication is required");
}
