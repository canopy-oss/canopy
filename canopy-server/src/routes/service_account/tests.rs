use std::sync::Arc;

use axum::{
    Extension,
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use canopy_protocol::{TenantId, UserId, chrono::Utc};
use canopy_server_repositories::{
    api_token::MockApiTokenRepository,
    plugin::MockPluginRepository,
    tenant::{AuthConfig, MockTenantRepository, Tenant, TenantOidcConfig},
    users::{MockUserRepository, Profile, User, UserKind, UserRole, UserStatus},
};
use canopy_services::{
    authn::AccountVerifier,
    authn::api_token::{ApiTokenService, BearerAuthService},
    authn::oauth::{CanopyOAuthSubject, MockOAuthServer, OAuthConfig, OAuthResourceService},
    authz::AuthorizationService,
    service_account::ServiceAccountService,
};
use http_body_util::BodyExt;
use oauth_as::{ClientId, IssuedToken, ScopeSet};
use serde_json::json;
use std::time::{Duration, SystemTime};
use tower::ServiceExt;
use uuid::Uuid;

use super::ServiceAccountResponse;
use crate::routes::extractors::session::tests as session;

fn sample_user(id: UserId, kind: UserKind, role: UserRole, status: UserStatus) -> User {
    let now = Utc::now();

    User {
        id,
        kind,
        status,
        role,
        revision: 1,
        profile: Profile {
            display_name: "Bot".into(),
            email: if kind == UserKind::Human {
                "admin@example.com".into()
            } else {
                String::new()
            },
            email_verified: kind == UserKind::Human,
            avatar_url: None,
        },
        description: Some("Automation".into()),
        created_by: None,
        created_at: now,
        profile_synced_at: now,
    }
}

fn enabled_tenants() -> Arc<MockTenantRepository> {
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

    Arc::new(tenants)
}

#[tokio::test]
async fn service_account_routes_enforce_admin_scopes_and_reject_conflicting_patch() {
    let admin_id = UserId::from(Uuid::from_u128(2));
    let sa_id = UserId::from(Uuid::from_u128(99));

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

    users
        .expect_create_service_account()
        .returning(move |_, _| {
            Ok(sample_user(
                sa_id,
                UserKind::ServiceAccount,
                UserRole::Member,
                UserStatus::Active,
            ))
        });

    users
        .expect_delete_service_account()
        .returning(move |_, id| {
            if id == sa_id {
                Ok(Some(sample_user(
                    sa_id,
                    UserKind::ServiceAccount,
                    UserRole::Member,
                    UserStatus::Active,
                )))
            } else {
                Ok(None)
            }
        });

    let users = Arc::new(users);
    let tenants = enabled_tenants();
    let accounts = AccountVerifier::new(users.clone(), tenants.clone());

    let api_tokens = Arc::new(ApiTokenService::new(
        Arc::new(MockApiTokenRepository::new()),
        accounts.clone(),
    ));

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
        accounts,
    ));

    let bearer = Arc::new(BearerAuthService::new(oauth_resource, api_tokens.clone()));

    let authz = Arc::new(AuthorizationService::new(
        users.clone(),
        tenants,
        Arc::new(MockPluginRepository::new()),
    ));

    let service = Arc::new(ServiceAccountService::new(users, authz, api_tokens));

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
