use std::sync::Arc;

use axum::{
    Extension,
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use canopy_protocol::chrono::Utc;
use canopy_protocol::{GroupId, TenantId, UserId};
use canopy_server_repositories::{
    plugin::MockPluginRepository,
    tenant::{MockTenantRepository, TenantRepositoryError, UserGroup},
    users::{
        AgentDetails, AgentTransportConfig, HumanDetails, MockUserRepository,
        ServiceAccountDetails, User, UserDetails, UserKind, UserRole, UserStatus,
    },
};
use canopy_services::{
    authn::{AccountVerifier, BearerAuthService},
    authz::AuthorizationService,
    tenant::TenantService,
    user::UserService,
};
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;
use uuid::Uuid;

use super::{GroupListResponse, GroupResponse, ServiceAccountResponse};
use crate::routes::extractors::session::tests as session;

fn sample_user(id: UserId, role: UserRole) -> User {
    let now = Utc::now();

    User {
        id,
        display_name: "Admin".into(),
        status: UserStatus::Active,
        role,
        revision: 1,
        details: UserDetails::Human(HumanDetails {
            email: "admin@example.com".into(),
            email_verified: true,
        }),
        created_at: now,
    }
}

fn app(users: MockUserRepository, tenants: MockTenantRepository) -> axum::Router {
    let users = Arc::new(users);
    let tenants = Arc::new(tenants);
    let plugins = Arc::new(MockPluginRepository::new());
    let accounts = AccountVerifier::new(users.clone(), tenants.clone());
    let user_service = Arc::new(UserService::new(
        users.clone(),
        accounts,
        Arc::new(canopy_services::token::TokenGenerator),
        Arc::new(canopy_services::object_storage::MockObjectStorage::new()),
    ));

    let authz = Arc::new(AuthorizationService::new(
        users.clone(),
        tenants.clone(),
        plugins,
    ));

    let service = Arc::new(TenantService::new(tenants, users, authz, user_service));

    axum::Router::from(super::router().with_state(service))
        .layer(Extension(session::verifier()))
        .layer(Extension(session::scoped_tenant()))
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
            root_plugin_instance: uuid::Uuid::nil().into(),
            auth: AuthConfig::Oidc(TenantOidcConfig {
                issuer_url: "https://idp.example".into(),
                client_id: "canopy".into(),
                client_secret: "secret".into(),
                redirect_uri: "https://canopy.example/api/auth/callback".into(),
                max_age_seconds: None,
            }),
        }))
    });

    let auth_users = Arc::new(auth_users);
    let accounts = AccountVerifier::new(auth_users.clone(), Arc::new(auth_tenants));

    let resource_service = Arc::new(OAuthResourceService::new(
        config,
        Arc::new(server),
        accounts.clone(),
    ));

    let bearer_service = Arc::new(BearerAuthService::new(
        resource_service,
        auth_users,
        accounts,
        Arc::new(canopy_services::token::TokenGenerator),
    ));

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

#[tokio::test]
async fn service_account_routes_enforce_admin_scopes_and_reject_conflicting_patch() {
    use canopy_server_repositories::tenant::{AuthConfig, Tenant, TenantOidcConfig};
    use canopy_services::authn::oauth::{
        CanopyOAuthSubject, MockOAuthServer, OAuthConfig, OAuthResourceService,
    };
    use oauth_as::{ClientId, IssuedToken, ScopeSet};
    use std::time::{Duration, SystemTime};

    fn sa_user(id: UserId, kind: UserKind, role: UserRole) -> User {
        let now = Utc::now();

        let details = match kind {
            UserKind::Human => UserDetails::Human(HumanDetails {
                email: "admin@example.com".into(),
                email_verified: true,
            }),
            UserKind::ServiceAccount => UserDetails::ServiceAccount(ServiceAccountDetails {
                description: Some("Automation".into()),
                created_by: None,
            }),
            UserKind::Agent => UserDetails::Agent(AgentDetails {
                description: Some("Automation".into()),
                system_prompt: Some("You are helpful.".into()),
                transport: AgentTransportConfig::AcpHttp {
                    endpoint_url: "https://agent.example.com/acp".into(),
                    bearer_token: Some("secret".into()),
                    headers: vec![("X-Custom".into(), "val".into())],
                    mcp_token_ttl_seconds: Some(3600),
                },
                created_by: None,
            }),
        };

        User {
            id,
            display_name: "Bot".into(),
            status: UserStatus::Active,
            role,
            revision: 1,
            details,
            created_at: now,
        }
    }

    let admin_id = UserId::from(Uuid::from_u128(2));
    let sa_id = UserId::from(Uuid::from_u128(99));

    let mut users = MockUserRepository::new();

    users.expect_get().returning(move |_, id| {
        if id == admin_id {
            Ok(Some(sa_user(id, UserKind::Human, UserRole::Admin)))
        } else if id == sa_id {
            Ok(Some(sa_user(
                id,
                UserKind::ServiceAccount,
                UserRole::Member,
            )))
        } else {
            Ok(None)
        }
    });

    users
        .expect_create()
        .returning(move |_, _| Ok(sa_user(sa_id, UserKind::ServiceAccount, UserRole::Member)));

    users.expect_delete().returning(move |_, id| {
        if id == sa_id {
            Ok(Some(sa_user(
                sa_id,
                UserKind::ServiceAccount,
                UserRole::Member,
            )))
        } else {
            Ok(None)
        }
    });

    let mut tenants = MockTenantRepository::new();

    tenants.expect_get().returning(|id| {
        Ok(Some(Tenant {
            id,
            slug: "acme".parse().unwrap(),
            root_plugin_instance: uuid::Uuid::nil().into(),
            auth: AuthConfig::Oidc(TenantOidcConfig {
                issuer_url: "https://idp.example".into(),
                client_id: "canopy".into(),
                client_secret: "secret".into(),
                redirect_uri: "https://canopy.example/api/auth/callback".into(),
                max_age_seconds: None,
            }),
        }))
    });

    let users = Arc::new(users);
    let tenants = Arc::new(tenants);
    let accounts = AccountVerifier::new(users.clone(), tenants.clone());

    let issuer = "https://canopy.example.com";
    let api_resource = format!("{issuer}/api");

    let config = OAuthConfig::builder(issuer)
        .resource_scopes(
            &api_resource,
            ["api:read", "api:write", "api:admin:read", "api:admin:write"],
        )
        .build();

    let mut oauth_server = MockOAuthServer::new();
    let resource_clone = api_resource.clone();

    oauth_server.expect_introspect().returning(move |token| {
        let scopes = match token {
            "std-write" => "api:write",
            "adm-write" => "api:admin:write",
            _ => return Ok(None),
        };

        let subject = CanopyOAuthSubject::new(TenantId::from(Uuid::from_u128(1)), admin_id);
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

    let oauth_resource = Arc::new(OAuthResourceService::new(
        config,
        Arc::new(oauth_server),
        accounts.clone(),
    ));

    let bearer = Arc::new(BearerAuthService::new(
        oauth_resource,
        users.clone(),
        accounts.clone(),
        Arc::new(canopy_services::token::TokenGenerator),
    ));

    let user_service = Arc::new(UserService::new(
        users.clone(),
        accounts,
        Arc::new(canopy_services::token::TokenGenerator),
        Arc::new(canopy_services::object_storage::MockObjectStorage::new()),
    ));

    let authz = Arc::new(AuthorizationService::new(
        users.clone(),
        tenants.clone(),
        Arc::new(MockPluginRepository::new()),
    ));

    let service = Arc::new(TenantService::new(tenants, users, authz, user_service));

    let router = axum::Router::from(super::router().with_state(service))
        .layer(Extension(session::verifier()))
        .layer(Extension(bearer));

    let insufficient = Request::builder()
        .method(Method::POST)
        .uri("/api/service-accounts")
        .header(header::AUTHORIZATION, "Bearer std-write")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "display_name": "Bot" }).to_string()))
        .unwrap();

    let response = router.clone().oneshot(insufficient).await.unwrap();

    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    assert!(
        response.headers()[header::WWW_AUTHENTICATE]
            .to_str()
            .unwrap()
            .contains("scope=\"api:admin:write\"")
    );

    let conflicting_patch = Request::builder()
        .method(Method::PATCH)
        .uri(format!("/api/service-accounts/{sa_id}"))
        .header(header::AUTHORIZATION, "Bearer adm-write")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "description": "x", "clear_description": true }).to_string(),
        ))
        .unwrap();

    assert_eq!(
        router
            .clone()
            .oneshot(conflicting_patch)
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );

    let create = Request::builder()
        .method(Method::POST)
        .uri("/api/service-accounts")
        .header(header::AUTHORIZATION, "Bearer adm-write")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "display_name": "Bot", "description": "Automation", "role": "member" })
                .to_string(),
        ))
        .unwrap();

    let response = router.clone().oneshot(create).await.unwrap();

    assert_eq!(response.status(), StatusCode::CREATED);

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let created: ServiceAccountResponse = serde_json::from_slice(&body).unwrap();

    assert_eq!(created.id, sa_id);

    let delete = Request::builder()
        .method(Method::DELETE)
        .uri(format!("/api/service-accounts/{sa_id}"))
        .header(header::AUTHORIZATION, "Bearer adm-write")
        .body(Body::empty())
        .unwrap();

    assert_eq!(
        router.oneshot(delete).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
}
