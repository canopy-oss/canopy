use std::sync::Arc;

use axum::{
    Extension,
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use canopy_protocol::chrono::Utc;
use canopy_protocol::{GroupId, TenantId, UserId};
use canopy_server_repositories::{
    api_token::MockApiTokenRepository,
    plugin::MockPluginRepository,
    tenant::{MockTenantRepository, TenantRepositoryError, UserGroup},
    users::{MockUserRepository, Profile, User, UserRole, UserStatus},
};
use canopy_services::{
    authn::api_token::{ApiTokenService, BearerAuthService},
    authz::AuthorizationService,
    tenant::TenantService,
};
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;
use uuid::Uuid;

use super::{GroupListResponse, GroupResponse};
use crate::routes::extractors::session::tests as session;

fn sample_user(id: UserId, role: UserRole) -> User {
    let now = Utc::now();

    User {
        id,
        kind: canopy_server_repositories::users::UserKind::Human,
        status: UserStatus::Active,
        role,
        revision: 1,
        profile: Profile {
            display_name: "Admin".into(),
            email: "admin@example.com".into(),
            email_verified: true,
            avatar_url: None,
        },
        description: None,
        created_by: None,
        created_at: now,
        profile_synced_at: now,
    }
}

fn app(users: MockUserRepository, tenants: MockTenantRepository) -> axum::Router {
    let users = Arc::new(users);
    let tenants = Arc::new(tenants);
    let plugins = Arc::new(MockPluginRepository::new());

    let authz = Arc::new(AuthorizationService::new(users, tenants.clone(), plugins));
    let service = Arc::new(TenantService::new(tenants, authz));

    axum::Router::from(super::router().with_state(service)).layer(Extension(session::verifier()))
}

fn request(
    method: Method,
    uri: &str,
    body: Option<serde_json::Value>,
    authenticated: bool,
) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);

    if authenticated {
        let token = session::cookie(uuid::Uuid::from_u128(2));

        builder = builder.header(header::COOKIE, token);
    }

    match body {
        Some(json) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json.to_string()))
            .expect("valid request"),
        None => builder.body(Body::empty()).expect("valid request"),
    }
}

#[tokio::test]
async fn create_group_requires_authentication() {
    let router = app(MockUserRepository::new(), MockTenantRepository::new());

    let response = router
        .oneshot(request(
            Method::POST,
            "/api/groups",
            Some(json!({ "name": "Engineering", "users": [] })),
            false,
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn create_group_forbids_members() {
    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(|_, id| Ok(Some(sample_user(id, UserRole::Member))));

    let router = app(users, MockTenantRepository::new());

    let response = router
        .oneshot(request(
            Method::POST,
            "/api/groups",
            Some(json!({ "name": "Engineering", "users": [] })),
            true,
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn create_and_list_and_get_groups_return_json_objects_with_no_store() {
    let group_id = GroupId::from(Uuid::from_u128(99));
    let member_id = UserId::from(Uuid::from_u128(42));

    let expected = UserGroup {
        id: group_id,
        name: "Engineering".into(),
        users: vec![member_id],
    };

    let mut users = MockUserRepository::new();
    let mut tenants = MockTenantRepository::new();

    users
        .expect_get()
        .returning(|_, id| Ok(Some(sample_user(id, UserRole::Admin))));

    let created = expected.clone();

    tenants
        .expect_create_group()
        .returning(move |_: TenantId, _, _| Ok(created.clone()));

    let listed = expected.clone();

    tenants
        .expect_list_groups()
        .returning(move |_| Ok(vec![listed.clone()]));

    let fetched = expected.clone();

    tenants
        .expect_get_group()
        .returning(move |_, _| Ok(Some(fetched.clone())));

    let router = app(users, tenants);

    let response = router
        .clone()
        .oneshot(request(
            Method::POST,
            "/api/groups",
            Some(json!({ "name": "Engineering", "users": [member_id] })),
            true,
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let parsed: GroupResponse = serde_json::from_slice(&body).unwrap();

    assert_eq!(parsed, GroupResponse::from(expected.clone()));

    let response = router
        .clone()
        .oneshot(request(Method::GET, "/api/groups", None, true))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let list: GroupListResponse = serde_json::from_slice(&body).unwrap();

    assert_eq!(list.groups, vec![GroupResponse::from(expected.clone())]);

    let response = router
        .oneshot(request(
            Method::GET,
            &format!("/api/groups/{group_id}"),
            None,
            true,
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let single: GroupResponse = serde_json::from_slice(&body).unwrap();

    assert_eq!(single, GroupResponse::from(expected));
}

#[tokio::test]
async fn update_and_delete_group_return_expected_statuses_and_map_not_found() {
    let group_id = GroupId::from(Uuid::from_u128(99));

    let updated = UserGroup {
        id: group_id,
        name: "Platform".into(),
        users: vec![],
    };

    let mut users = MockUserRepository::new();
    let mut tenants = MockTenantRepository::new();

    users
        .expect_get()
        .returning(|_, id| Ok(Some(sample_user(id, UserRole::Owner))));

    let updated_clone = updated.clone();

    tenants
        .expect_update_group()
        .returning(move |_, _, _| Ok(updated_clone.clone()));

    let deleted_clone = updated.clone();

    tenants
        .expect_delete_group()
        .returning(move |_, _| Ok(Some(deleted_clone.clone())));

    let router = app(users, tenants);

    let response = router
        .clone()
        .oneshot(request(
            Method::PUT,
            &format!("/api/groups/{group_id}"),
            Some(json!({ "name": "Platform", "users": [] })),
            true,
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let parsed: GroupResponse = serde_json::from_slice(&body).unwrap();

    assert_eq!(parsed, GroupResponse::from(updated));

    let response = router
        .oneshot(request(
            Method::DELETE,
            &format!("/api/groups/{group_id}"),
            None,
            true,
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::NO_CONTENT);

    let mut users = MockUserRepository::new();
    let mut tenants = MockTenantRepository::new();

    users
        .expect_get()
        .returning(|_, id| Ok(Some(sample_user(id, UserRole::Owner))));

    tenants
        .expect_update_group()
        .returning(|_, _, _| Err(TenantRepositoryError::NotFound));

    tenants.expect_delete_group().returning(|_, _| Ok(None));

    let router = app(users, tenants);

    let response = router
        .clone()
        .oneshot(request(
            Method::PUT,
            &format!("/api/groups/{group_id}"),
            Some(json!({ "name": "Platform", "users": [] })),
            true,
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let response = router
        .oneshot(request(
            Method::DELETE,
            &format!("/api/groups/{group_id}"),
            None,
            true,
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn create_group_rejects_unknown_fields() {
    let router = app(MockUserRepository::new(), MockTenantRepository::new());

    let response = router
        .oneshot(request(
            Method::POST,
            "/api/groups",
            Some(json!({ "name": "Engineering", "users": [], "extra": true })),
            true,
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let error: canopy_api_client::types::ErrorResponse = serde_json::from_slice(&body).unwrap();

    assert_eq!(error.code, 422);
    assert_eq!(error.message, "Invalid request fields");
}

#[tokio::test]
async fn group_routes_require_admin_scopes_for_bearer_tokens() {
    use canopy_server_repositories::tenant::{AuthConfig, Tenant, TenantOidcConfig};
    use canopy_services::{
        authn::AccountVerifier,
        authn::oauth::{CanopyOAuthSubject, MockOAuthServer, OAuthConfig, OAuthResourceService},
    };
    use oauth_as::{ClientId, IssuedToken, ScopeSet};
    use std::time::{Duration, SystemTime};

    let issuer = "https://canopy.example.com";
    let api_resource = format!("{issuer}/api");
    let config = OAuthConfig::builder(issuer)
        .resource_scopes(
            &api_resource,
            ["api:read", "api:write", "api:admin:read", "api:admin:write"],
        )
        .build();

    let mut server = MockOAuthServer::new();
    let resource_clone = api_resource.clone();

    server.expect_introspect().returning(move |token| {
        let scopes = match token {
            "std-read" => "api:read",
            "std-write" => "api:write",
            "adm-read" => "api:admin:read",
            _ => return Ok(None),
        };

        let subject = CanopyOAuthSubject::new(
            TenantId::from(Uuid::from_u128(1)),
            UserId::from(Uuid::from_u128(2)),
        );

        let now = SystemTime::now();

        let mut issued = IssuedToken::new(
            token,
            ClientId::new("canopy-cli"),
            Some(subject.to_string()),
            ScopeSet::parse(scopes).unwrap(),
            now + Duration::from_secs(600),
            now,
        );

        issued.resource = vec![resource_clone.clone()];

        Ok(Some(Arc::new(issued)))
    });

    let mut auth_users = MockUserRepository::new();

    auth_users
        .expect_get()
        .returning(|_, id| Ok(Some(sample_user(id, UserRole::Admin))));

    let mut auth_tenants = MockTenantRepository::new();

    auth_tenants.expect_get().returning(|id| {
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

    let accounts = AccountVerifier::new(Arc::new(auth_users), Arc::new(auth_tenants));

    let resource_service = Arc::new(OAuthResourceService::new(
        config,
        Arc::new(server),
        accounts.clone(),
    ));

    let api_tokens = Arc::new(ApiTokenService::new(
        Arc::new(MockApiTokenRepository::new()),
        accounts,
    ));

    let bearer_service = Arc::new(BearerAuthService::new(resource_service, api_tokens));

    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(|_, id| Ok(Some(sample_user(id, UserRole::Admin))));

    let mut tenants = MockTenantRepository::new();

    tenants.expect_list_groups().returning(|_| Ok(vec![]));

    let router = app(users, tenants).layer(Extension(bearer_service));

    let read_with_std = Request::builder()
        .method(Method::GET)
        .uri("/api/groups")
        .header(header::AUTHORIZATION, "Bearer std-read")
        .body(Body::empty())
        .unwrap();

    let response = router.clone().oneshot(read_with_std).await.unwrap();

    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    assert!(
        response.headers()[header::WWW_AUTHENTICATE]
            .to_str()
            .unwrap()
            .contains("scope=\"api:admin:read\"")
    );

    let write_with_std = Request::builder()
        .method(Method::POST)
        .uri("/api/groups")
        .header(header::AUTHORIZATION, "Bearer std-write")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "name": "Eng", "users": [] }).to_string(),
        ))
        .unwrap();

    let response = router.clone().oneshot(write_with_std).await.unwrap();

    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    assert!(
        response.headers()[header::WWW_AUTHENTICATE]
            .to_str()
            .unwrap()
            .contains("scope=\"api:admin:write\"")
    );

    let write_with_adm_read = Request::builder()
        .method(Method::POST)
        .uri("/api/groups")
        .header(header::AUTHORIZATION, "Bearer adm-read")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "name": "Eng", "users": [] }).to_string(),
        ))
        .unwrap();

    let response = router.clone().oneshot(write_with_adm_read).await.unwrap();

    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    assert!(
        response.headers()[header::WWW_AUTHENTICATE]
            .to_str()
            .unwrap()
            .contains("scope=\"api:admin:write\"")
    );

    let read_with_adm_read = Request::builder()
        .method(Method::GET)
        .uri("/api/groups")
        .header(header::AUTHORIZATION, "Bearer adm-read")
        .body(Body::empty())
        .unwrap();

    let response = router.oneshot(read_with_adm_read).await.unwrap();

    assert_eq!(response.status(), StatusCode::OK);
}
