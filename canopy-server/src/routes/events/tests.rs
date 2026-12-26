use std::sync::Arc;

use axum::{
    Extension,
    body::Body,
    http::{Request, StatusCode, header},
};
use canopy_protocol::{ApiScope, McpScope, Scope, chrono::Utc};
use canopy_server_event_bus::MockEventBus;
use canopy_server_repositories::{
    plugin::MockPluginRepository,
    tenant::{AuthConfig, MockTenantRepository, Tenant, TenantOidcConfig},
    users::{
        ApiToken, MockUserRepository, ServiceAccountDetails, User, UserDetails, UserRole,
        UserStatus,
    },
};
use canopy_services::{
    authn::{
        API_TOKEN_PREFIX, AccountVerifier, BearerAuthService,
        oauth::{MockOAuthServer, OAuthConfig, OAuthResourceService},
    },
    authz::AuthorizationService,
    events::{EventService, EventServiceConfig},
    token::{TokenFactory, TokenGenerator},
};
use tower::ServiceExt;
use uuid::Uuid;

use super::{RequestOrigins, router};
use crate::routes::extractors::session::tests as session;

const ORIGIN: &str = "https://canopy.example.com";

fn sample_user(id: canopy_protocol::UserId) -> User {
    let now = Utc::now();

    User {
        id,
        display_name: "Bot".into(),
        status: UserStatus::Active,
        role: UserRole::Member,
        revision: 1,
        details: UserDetails::ServiceAccount(ServiceAccountDetails {
            description: None,
            created_by: None,
        }),
        created_at: now,
    }
}

fn token(secret: &str, scopes: Vec<Scope>) -> ApiToken {
    ApiToken {
        id: Uuid::from_u128(70).into(),
        tenant_id: Uuid::from_u128(1).into(),
        user_id: Uuid::from_u128(2).into(),
        name: "bot".into(),
        token_prefix: secret.chars().take(12).collect(),
        token_hash: TokenGenerator::new().hash(secret),
        scopes,
        expires_at: None,
        revoked_at: None,
        last_used_at: None,
        created_at: Utc::now(),
        created_by: None,
        acp_session_id: None,
    }
}

fn app(tokens: Vec<ApiToken>) -> axum::Router {
    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(|_, id| Ok(Some(sample_user(id))));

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
                redirect_uri: format!("{ORIGIN}/api/auth/callback"),
                max_age_seconds: None,
            }),
        }))
    });

    users
        .expect_find_api_token_by_hash()
        .returning(move |hash| {
            Ok(tokens
                .iter()
                .find(|token| token.token_hash == hash)
                .cloned())
        });

    users
        .expect_touch_api_token_last_used()
        .returning(|_, _, _| Ok(()));

    let users = Arc::new(users);
    let tenants = Arc::new(tenants);
    let accounts = AccountVerifier::new(users.clone(), tenants.clone());

    let oauth = Arc::new(OAuthResourceService::new(
        OAuthConfig::builder(ORIGIN).build(),
        Arc::new(MockOAuthServer::new()),
        accounts.clone(),
    ));

    let bearer = Arc::new(BearerAuthService::new(
        oauth,
        users.clone(),
        accounts,
        Arc::new(canopy_services::token::TokenGenerator),
    ));

    let authorization = Arc::new(AuthorizationService::new(
        users,
        tenants,
        Arc::new(MockPluginRepository::new()),
    ));

    let service = Arc::new(EventService::new(
        authorization,
        Arc::new(MockEventBus::new()),
        EventServiceConfig::default(),
    ));

    let origins = RequestOrigins::new(Some(ORIGIN.parse().unwrap()));

    router(service, origins)
        .layer(Extension(session::verifier()))
        .layer(Extension(session::scoped_tenant()))
        .layer(Extension(bearer))
}

fn request(headers: &[(&str, String)]) -> Request<Body> {
    let mut builder = Request::builder().method("GET").uri("/api/events");

    for (name, value) in headers {
        builder = builder.header(*name, value);
    }

    builder.body(Body::empty()).unwrap()
}

#[tokio::test]
async fn unauthenticated_and_invalid_credentials_are_rejected_before_upgrade() {
    let secret = format!("{API_TOKEN_PREFIX}events-secret-0123456789");
    let app = app(vec![token(&secret, vec![Scope::Api(ApiScope::Read)])]);

    assert_eq!(
        app.clone().oneshot(request(&[])).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );

    let invalid = request(&[(header::AUTHORIZATION.as_str(), "Bearer cnp_unknown".into())]);

    assert_eq!(
        app.oneshot(invalid).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn bearer_tokens_need_api_read_but_not_an_origin() {
    let read_secret = format!("{API_TOKEN_PREFIX}events-read-0123456789");
    let mcp_secret = format!("{API_TOKEN_PREFIX}events-mcp-0123456789");

    let app = app(vec![
        token(&read_secret, vec![Scope::Api(ApiScope::Read)]),
        token(&mcp_secret, vec![Scope::Mcp(McpScope::Access)]),
    ]);

    let missing_scope = request(&[(
        header::AUTHORIZATION.as_str(),
        format!("Bearer {mcp_secret}"),
    )]);

    assert_eq!(
        app.clone().oneshot(missing_scope).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );

    // Authentication succeeds; the plain GET then fails only because it is not a WebSocket upgrade.
    let authenticated = request(&[
        (
            header::AUTHORIZATION.as_str(),
            format!("Bearer {read_secret}"),
        ),
        (header::ORIGIN.as_str(), "https://attacker.example".into()),
    ]);

    let status = app.oneshot(authenticated).await.unwrap().status();

    assert_ne!(status, StatusCode::UNAUTHORIZED);
    assert_ne!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn cookie_sessions_must_present_a_permitted_origin() {
    let app = app(vec![]);
    let cookie = session::cookie(Uuid::from_u128(2));

    let cross_site = request(&[
        (header::COOKIE.as_str(), cookie.clone()),
        (header::ORIGIN.as_str(), "https://attacker.example".into()),
    ]);

    assert_eq!(
        app.clone().oneshot(cross_site).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );

    let same_site = request(&[
        (header::COOKIE.as_str(), cookie),
        (header::ORIGIN.as_str(), ORIGIN.into()),
    ]);

    let status = app.oneshot(same_site).await.unwrap().status();

    assert_ne!(status, StatusCode::UNAUTHORIZED);
    assert_ne!(status, StatusCode::FORBIDDEN);
}
