use std::sync::Arc;

use axum::{
    Extension,
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use canopy_protocol::chrono::Utc;
use canopy_server_repositories::{
    api_token::MockApiTokenRepository,
    tenant::{AuthConfig, MockTenantRepository, Tenant, TenantOidcConfig},
    users::{MockUserRepository, Profile, User, UserKind, UserRole, UserStatus},
};
use canopy_services::{authn::AccountVerifier, authn::api_token::ApiTokenService};
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;
use uuid::Uuid;

use super::{ApiTokenListResponse, CreatedApiTokenResponse};
use crate::routes::extractors::session::tests as session;

fn app(tokens: MockApiTokenRepository, role: UserRole) -> axum::Router {
    let mut users = MockUserRepository::new();

    users.expect_get().returning(move |_, id| {
        let now = Utc::now();

        Ok(Some(User {
            id,
            kind: UserKind::Human,
            status: UserStatus::Active,
            role,
            revision: 1,
            profile: Profile {
                display_name: "Alice".into(),
                email: "alice@example.com".into(),
                email_verified: true,
                avatar_url: None,
            },
            description: None,
            created_by: None,
            created_at: now,
            profile_synced_at: now,
        }))
    });

    let mut tenants = MockTenantRepository::new();

    tenants.expect_get().returning(|id| {
        Ok(Some(Tenant {
            id,
            slug: "acme".parse().unwrap(),
            root_plugin_instance: None,
            auth: AuthConfig::Oidc(TenantOidcConfig {
                issuer_url: "https://idp.example".into(),
                client_id: "canopy".into(),
                client_secret: "secret".into(),
                redirect_uri: "https://canopy.example/api/auth/callback".into(),
                max_age_seconds: None,
            }),
        }))
    });

    let accounts = AccountVerifier::new(Arc::new(users), Arc::new(tenants));
    let service = Arc::new(ApiTokenService::new(Arc::new(tokens), accounts));

    axum::Router::from(super::router().with_state(service)).layer(Extension(session::verifier()))
}

#[tokio::test]
async fn personal_token_routes_require_session_and_reject_bearer_tokens() {
    let router = app(MockApiTokenRepository::new(), UserRole::Member);

    let anon = Request::builder()
        .method(Method::GET)
        .uri("/api/user/me/tokens")
        .body(Body::empty())
        .unwrap();

    assert_eq!(
        router.clone().oneshot(anon).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );

    let bearer = Request::builder()
        .method(Method::GET)
        .uri("/api/user/me/tokens")
        .header(header::AUTHORIZATION, "Bearer cnp_some-token")
        .body(Body::empty())
        .unwrap();

    assert_eq!(
        router.oneshot(bearer).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn personal_token_crud_enforces_validation_and_role_scopes() {
    let mut repo = MockApiTokenRepository::new();

    repo.expect_create().returning(Ok);
    repo.expect_list_for_user().returning(|_, _| Ok(vec![]));
    repo.expect_revoke().returning(|_, _, _, _| Ok(true));

    let router = app(repo, UserRole::Member);
    let cookie = session::cookie(Uuid::from_u128(2));

    let invalid_scope = Request::builder()
        .method(Method::POST)
        .uri("/api/user/me/tokens")
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "name": "pat", "scopes": ["api:bogus"] }).to_string(),
        ))
        .unwrap();

    assert_eq!(
        router
            .clone()
            .oneshot(invalid_scope)
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );

    let forbidden_admin_scope = Request::builder()
        .method(Method::POST)
        .uri("/api/user/me/tokens")
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "name": "pat", "scopes": ["api:admin:read"] }).to_string(),
        ))
        .unwrap();

    assert_eq!(
        router
            .clone()
            .oneshot(forbidden_admin_scope)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    let create = Request::builder()
        .method(Method::POST)
        .uri("/api/user/me/tokens")
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "name": "laptop", "scopes": ["api:read", "mcp:access"] }).to_string(),
        ))
        .unwrap();

    let response = router.clone().oneshot(create).await.unwrap();

    assert_eq!(response.status(), StatusCode::CREATED);

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let created: CreatedApiTokenResponse = serde_json::from_slice(&body).unwrap();

    assert!(created.token.starts_with("cnp_"));
    assert_eq!(created.token_info.name, "laptop");

    let list = Request::builder()
        .method(Method::GET)
        .uri("/api/user/me/tokens")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();

    let response = router.clone().oneshot(list).await.unwrap();

    assert_eq!(response.status(), StatusCode::OK);

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let listed: ApiTokenListResponse = serde_json::from_slice(&body).unwrap();

    assert!(listed.tokens.is_empty());

    let revoke = Request::builder()
        .method(Method::DELETE)
        .uri(format!("/api/user/me/tokens/{}", created.token_info.id))
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();

    assert_eq!(
        router.oneshot(revoke).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
}
