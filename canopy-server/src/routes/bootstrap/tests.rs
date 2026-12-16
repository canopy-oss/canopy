use axum::http::header;
use axum::{Router, body::Body, http::Request};
use canopy_api_client::types;
use canopy_server_repositories::{
    plugin::{MockPluginRepository, PluginInstance, PluginInstanceId},
    tenant::{AuthConfig, MockTenantRepository, Tenant, TenantId},
    users::{MockUserRepository, Profile, User, UserId, UserStatus},
};
use http_body_util::BodyExt;
use tower::ServiceExt;
use uuid::Uuid;

use super::*;
use crate::routes::extractors::session::tests::{cookie, verifier};

fn app(root: Option<PluginInstanceId>) -> Router {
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
            kind: canopy_server_repositories::users::UserKind::Human,
            status: UserStatus::Active,
            role: canopy_server_repositories::users::UserRole::Owner,
            revision: 1,
            profile: Profile {
                display_name: "Alice Example".into(),
                email: "alice@example.com".into(),
                email_verified: true,
                avatar_url: None,
            },
            description: None,
            created_by: None,
            created_at: Default::default(),
            profile_synced_at: Default::default(),
        }))
    });

    if let Some(root) = root {
        plugins.expect_get_instance().returning(move |tenant, id| {
            assert_eq!(tenant, tenant_id);
            assert_eq!(id, root);

            Ok(Some(PluginInstance {
                id,
                identity: canopy_plugin_cache::PluginIdentity {
                    name: "example/tasks".parse().unwrap(),
                    version: "2.0.0".parse().unwrap(),
                },
                parent: None,
                config: canopy_protocol::JsonObject::new(),
                metadata: canopy_protocol::JsonObject::new(),
                created_at: Default::default(),
                updated_at: Default::default(),
                created_by: user_id,
                updated_by: user_id,
            }))
        });
    }

    let bootstrap = BootstrapService::new(Arc::new(users), Arc::new(tenants), Arc::new(plugins));

    Router::from(router())
        .layer(Extension(Arc::new(bootstrap)))
        .layer(Extension(verifier()))
}

#[tokio::test]
async fn bootstrap_uses_the_signed_in_tenant() {
    let root = PluginInstanceId::from(Uuid::from_u128(3));
    let session = cookie(uuid::Uuid::from_u128(2));

    let response = app(Some(root))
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

    assert_eq!(bootstrap.user_profile.display_name, "Alice Example");
    assert!(bootstrap.user_profile.avatar_url.is_none());

    assert_eq!(bootstrap.user_profile.role, types::UserRole::Owner);

    assert_eq!(bootstrap.tenant_info.slug, "test-tenant");

    assert_eq!(
        bootstrap.root_plugin,
        types::PluginInstance {
            instance_id: root.into(),
            name: "example/tasks".into(),
            version: "2.0.0".into(),
        },
    );
}

#[tokio::test]
async fn bootstrap_without_a_root_plugin_returns_conflict() {
    let session = cookie(uuid::Uuid::from_u128(2));

    let response = app(None)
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
    let response = app(None)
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
