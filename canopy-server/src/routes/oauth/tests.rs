use std::sync::Arc;

use axum::{
    Extension, Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use canopy_api_client::types::{ConsentDecision, ConsentDecisionResponse};
use canopy_server_repositories::{tenant::MockTenantRepository, users::MockUserRepository};
use canopy_server_repositories_seaorm::{
    SeaOrmOAuthRepository, SeaOrmPendingOAuthAuthorizationRepository, connect, migrate,
};
use canopy_services::authn::{
    BearerAuthService,
    oauth::{
        AuthorizationServer, MockClientMetadataResolver, OAuthConfig, OAuthConsentService,
        OAuthResourceService,
    },
};
use http_body_util::BodyExt;
use oauth_as::pkce::code_challenge_s256;
use tower::ServiceExt;

use crate::routes::auth::cookies::AuthCookies;

use super::{RequestOrigins, consent_router, router};
use crate::routes::extractors::session::tests::cookie;

const ORIGIN: &str = "https://canopy.example.com";
const CLIENT_ID: &str = "https://client.example.com/oauth/client.json";
const REDIRECT_URI: &str = "http://127.0.0.1:41234/callback";

async fn build_app() -> Router {
    let db = connect("sqlite::memory:").await.unwrap();

    migrate(&db).await.unwrap();

    let tenants_db = canopy_server_repositories_seaorm::SeaOrmTenantRepository::new(db.clone());
    let users_db = canopy_server_repositories_seaorm::SeaOrmUserRepository::new(db.clone());
    let session_repo =
        Arc::new(canopy_server_repositories_seaorm::SeaOrmSessionRepository::new(db.clone()));
    let cookie_user_id = uuid::Uuid::from_u128(2);
    let now = chrono::Utc::now();

    let tenant = canopy_server_repositories::tenant::TenantRepository::create(
        &tenants_db,
        canopy_server_repositories::tenant::NewTenant {
            slug: "acme".parse().unwrap(),
            auth: canopy_server_repositories::tenant::AuthConfig::Disabled,
        },
    )
    .await
    .unwrap();

    let user = canopy_server_repositories::users::UserRepository::create(
        &users_db,
        tenant.id,
        canopy_server_repositories::users::NewUser {
            display_name: "Alice".into(),
            role: canopy_server_repositories::users::UserRole::Member,
            details: canopy_server_repositories::users::UserDetails::Human(
                canopy_server_repositories::users::HumanDetails {
                    email: "alice@example.com".into(),
                    email_verified: true,
                },
            ),
        },
    )
    .await
    .unwrap();

    let session = canopy_server_repositories::session::Session {
        id: uuid::Uuid::new_v4(),
        user_id: user.id,
        tenant_id: tenant.id,
        token_hash: canopy_services::authn::session_hash(
            cookie(cookie_user_id).split_once('=').unwrap().1,
        ),
        identity_provider_issuer: "https://idp.example".into(),
        created_at: now,
        authenticated_at: now,
        expires_at: now + chrono::Duration::hours(1),
        revoked_at: None,
    };

    canopy_server_repositories::session::SessionRepository::create(session_repo.as_ref(), session)
        .await
        .unwrap();

    let oauth_repository = SeaOrmOAuthRepository::new(db.clone());
    let pending_oauth_repository = Arc::new(SeaOrmPendingOAuthAuthorizationRepository::new(db));

    let config = OAuthConfig::builder(ORIGIN)
        .resource_scopes(format!("{ORIGIN}/mcp"), ["mcp:access", "mcp:read"])
        .resource_scopes(
            format!("{ORIGIN}/api"),
            ["api:read", "api:write", "api:admin:read", "api:admin:write"],
        )
        .supported_scopes([
            "mcp:access",
            "mcp:read",
            "api:read",
            "api:write",
            "api:admin:read",
            "api:admin:write",
        ])
        .default_scope("mcp:access")
        .build();

    let mut resolver = MockClientMetadataResolver::new();

    resolver.expect_fetch().returning(|url, _| {
        Ok(serde_json::json!({
            "client_id": url.as_str(),
            "client_name": "Test MCP Client",
            "redirect_uris": [REDIRECT_URI],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "scope": "mcp:access mcp:read",
            "token_endpoint_auth_method": "none"
        })
        .to_string()
        .into_bytes())
    });

    let server = AuthorizationServer::new(config.to_server_config(), oauth_repository);

    for client in canopy_services::authn::oauth::first_party_clients().unwrap() {
        server.register_client(client).await.unwrap();
    }

    let server = Arc::new(server);

    let mut users = MockUserRepository::new();
    let mut tenants = MockTenantRepository::new();

    users.expect_get().returning(|_, id| {
        use canopy_server_repositories::users::{
            HumanDetails, User, UserDetails, UserRole, UserStatus,
        };

        let now = chrono::Utc::now();

        Ok(Some(User {
            id,
            display_name: "Alice".into(),
            status: UserStatus::Active,
            role: UserRole::Member,
            revision: 1,
            details: UserDetails::Human(HumanDetails {
                email: "alice@example.com".into(),
                email_verified: true,
            }),
            created_at: now,
        }))
    });

    tenants.expect_get().returning(|id| {
        use canopy_server_repositories::tenant::{AuthConfig, Tenant, TenantOidcConfig};

        Ok(Some(Tenant {
            id,
            slug: "acme".parse().unwrap(),
            root_plugin_instance: None,
            auth: AuthConfig::Oidc(TenantOidcConfig {
                issuer_url: "https://idp.example".into(),
                client_id: "canopy".into(),
                client_secret: "secret".into(),
                redirect_uri: format!("{ORIGIN}/api/auth/callback"),
                max_age_seconds: None,
            }),
        }))
    });

    let users = Arc::new(users);
    let tenants = Arc::new(tenants);
    let accounts = canopy_services::authn::AccountVerifier::new(users.clone(), tenants);

    let sessions = Arc::new(
        canopy_services::authn::SessionService::new(
            session_repo,
            accounts.clone(),
            canopy_services::authn::SessionConfig::default(),
        )
        .unwrap(),
    );

    let resources = Arc::new(OAuthResourceService::new(
        config.clone(),
        server.clone(),
        accounts.clone(),
    ));

    let bearer = Arc::new(BearerAuthService::new(
        resources.clone(),
        users.clone(),
        accounts.clone(),
        Arc::new(canopy_services::token::TokenGenerator),
    ));

    let oauth_consent = Arc::new(OAuthConsentService::new(
        config,
        server.clone(),
        pending_oauth_repository,
        accounts.clone(),
        Arc::new(resolver),
    ));

    let user_service = Arc::new(canopy_services::user::UserService::new(
        users,
        accounts,
        Arc::new(canopy_services::token::TokenGenerator),
        Arc::new(canopy_services::object_storage::MockObjectStorage::new()),
    ));
    let origins = RequestOrigins::new(Some(ORIGIN.parse().unwrap()));

    router(server, oauth_consent.clone())
        .merge(Router::from(
            crate::routes::auth::router().with_state(origins.clone()),
        ))
        .merge(Router::from(consent_router().with_state(origins)))
        .merge(Router::from(
            crate::routes::user::router().with_state(user_service),
        ))
        .layer(Extension(resources))
        .layer(Extension(bearer))
        .layer(Extension(oauth_consent))
        .layer(Extension(sessions))
        .layer(Extension(AuthCookies::Secure))
}

#[tokio::test]
async fn native_cli_accepts_dynamic_ports_only_on_its_loopback_callback() {
    let app = build_app().await;

    let challenge =
        code_challenge_s256("0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ");

    for (redirect, resource, expected_location) in [
        (REDIRECT_URI, "api", Some("/oauth/consent?txn=")),
        ("http://127.0.0.1:41234/other", "api", None),
        ("https://other.example/callback", "api", None),
        (
            REDIRECT_URI,
            "mcp",
            Some("http://127.0.0.1:41234/callback?error=invalid_scope"),
        ),
    ] {
        let uri = format!(
            "/authorize?response_type=code&client_id=canopy-cli&redirect_uri={}&code_challenge={challenge}&code_challenge_method=S256&scope=api%3Aread&state=s1&resource={}",
            urlencoding_minimal(redirect),
            urlencoding_minimal(&format!("{ORIGIN}/{resource}"))
        );

        let response = app
            .clone()
            .oneshot(Request::get(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();

        if let Some(prefix) = expected_location {
            assert_eq!(response.status(), StatusCode::SEE_OTHER);

            assert!(
                response.headers()[header::LOCATION]
                    .to_str()
                    .unwrap()
                    .starts_with(prefix)
            );
        } else {
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        }
    }
}

#[tokio::test]
async fn malformed_token_form_returns_oauth_json_error() {
    let app = build_app().await;

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/token")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"grant_type":"authorization_code"}"#))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let body: serde_json::Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();

    assert_eq!(body["error"], "invalid_request");
}

#[tokio::test]
async fn invalid_scope_redirects_error_with_state_and_iss_for_verified_client() {
    let app = build_app().await;

    let verifier = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let challenge = code_challenge_s256(verifier);

    let authorize_uri = format!(
        "/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&scope=admin:all&state=s1",
        urlencoding_minimal(CLIENT_ID),
        urlencoding_minimal(REDIRECT_URI),
        challenge,
    );

    let response = app
        .oneshot(
            Request::builder()
                .uri(&authorize_uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let location = response
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();

    assert!(location.starts_with(REDIRECT_URI), "{location}");
    assert!(location.contains("error=invalid_scope"), "{location}");
    assert!(location.contains("state=s1"), "{location}");
    assert!(
        location.contains(&format!("iss={}", urlencoding_minimal(ORIGIN))),
        "{location}"
    );
}

fn urlencoding_minimal(input: &str) -> String {
    let mut out = String::with_capacity(input.len());

    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }

    out
}

#[tokio::test]
async fn denial_requires_same_origin_and_clears_the_binding_cookie() {
    let app = build_app().await;
    let challenge =
        code_challenge_s256("0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ");

    let uri = format!(
        "/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge={challenge}&code_challenge_method=S256&scope=mcp%3Aaccess&state=s1",
        urlencoding_minimal(CLIENT_ID),
        urlencoding_minimal(REDIRECT_URI),
    );

    let response = app
        .clone()
        .oneshot(Request::get(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let txn = response.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .strip_prefix("/oauth/consent?txn=")
        .unwrap();

    let cookie = response.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();

    let decision = ConsentDecision {
        txn: txn.parse().unwrap(),
        approved: false,
    };

    let request = |origin: &str| {
        Request::post("/api/oauth/consent/decision")
            .header(header::ORIGIN, origin)
            .header(
                header::COOKIE,
                format!(
                    "{cookie}; {}",
                    super::super::extractors::session::tests::cookie(uuid::Uuid::from_u128(2))
                ),
            )
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&decision).unwrap()))
            .unwrap()
    };

    let refused = app
        .clone()
        .oneshot(request("https://other.example"))
        .await
        .unwrap();

    assert_eq!(refused.status(), StatusCode::FORBIDDEN);

    let denied = app.oneshot(request(ORIGIN)).await.unwrap();

    assert_eq!(denied.status(), StatusCode::OK);
    assert_eq!(denied.headers()[header::CACHE_CONTROL], "no-store");

    let cleared = denied.headers()[header::SET_COOKIE].to_str().unwrap();

    assert!(cleared.starts_with(&format!("__Host-canopy_oauth_{txn}=")));
    assert!(cleared.contains("Max-Age=0"));

    let body = denied.into_body().collect().await.unwrap().to_bytes();
    let decision: ConsentDecisionResponse = serde_json::from_slice(&body).unwrap();
    let redirect = decision
        .redirect_url
        .expect("expected access_denied redirect");

    assert!(redirect.starts_with(&format!("{REDIRECT_URI}?")));
    assert!(redirect.contains("error=access_denied"), "{redirect}");
    assert!(redirect.contains("state=s1"), "{redirect}");
    assert!(
        redirect.contains("iss=https%3A%2F%2Fcanopy.example.com"),
        "{redirect}"
    );
}

async fn json_response(app: &Router, request: Request<Body>) -> serde_json::Value {
    let response = app.clone().oneshot(request).await.unwrap();

    assert_eq!(response.status(), StatusCode::OK);

    let body = response.into_body().collect().await.unwrap().to_bytes();

    serde_json::from_slice(&body).unwrap()
}

fn token_request(form: String) -> Request<Body> {
    Request::post("/token")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(format!("client_id=canopy-cli&{form}")))
        .unwrap()
}

#[tokio::test]
async fn cli_consent_refresh_and_grant_revocation() {
    exercise_revocation(false).await;
}

#[tokio::test]
async fn logout_everywhere_revokes_both_browser_and_cli_access() {
    exercise_revocation(true).await;
}

async fn exercise_revocation(everywhere: bool) {
    let app = build_app().await;
    let verifier = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let challenge = code_challenge_s256(verifier);
    let resource = urlencoding_minimal(&format!("{ORIGIN}/api"));
    let redirect = urlencoding_minimal(REDIRECT_URI);

    let uri = format!(
        "/authorize?response_type=code&client_id=canopy-cli&redirect_uri={redirect}&code_challenge={challenge}&code_challenge_method=S256&scope=api%3Aread&state=s1&resource={resource}"
    );

    let response = app
        .clone()
        .oneshot(Request::get(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();

    let txn = response.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .strip_prefix("/oauth/consent?txn=")
        .unwrap();

    let binding = response.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();

    let session = cookie(uuid::Uuid::from_u128(2));
    let cookies = format!("{session}; {binding}");

    let review = Request::get(format!("/api/oauth/consent?txn={txn}"))
        .header(header::COOKIE, &cookies)
        .body(Body::empty())
        .unwrap();

    assert_eq!(json_response(&app, review).await["client_id"], "canopy-cli");

    let approve = Request::post("/api/oauth/consent/decision")
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, &cookies)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::json!({"txn":txn,"approved":true}).to_string(),
        ))
        .unwrap();

    let decision = json_response(&app, approve).await;

    let code = decision["redirect_url"]
        .as_str()
        .unwrap()
        .split_once("code=")
        .unwrap()
        .1
        .split('&')
        .next()
        .unwrap();

    let form = format!(
        "grant_type=authorization_code&code={code}&redirect_uri={redirect}&code_verifier={verifier}&resource={resource}"
    );

    let tokens = json_response(&app, token_request(form)).await;

    let refresh = tokens["refresh_token"].as_str().unwrap();

    let rotated = json_response(
        &app,
        token_request(format!("grant_type=refresh_token&refresh_token={refresh}")),
    )
    .await;

    assert_ne!(tokens["refresh_token"], rotated["refresh_token"]);

    let profile = || {
        Request::get("/api/user/me")
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", rotated["access_token"].as_str().unwrap()),
            )
            .body(Body::empty())
            .unwrap()
    };

    assert_eq!(
        json_response(&app, profile()).await["display_name"],
        "Alice"
    );

    let grants = json_response(
        &app,
        Request::get("/api/oauth/grants")
            .header(header::COOKIE, &session)
            .body(Body::empty())
            .unwrap(),
    )
    .await;

    let request = if everywhere {
        Request::post("/api/auth/logout-everywhere")
    } else {
        Request::delete(format!(
            "/api/oauth/grants/{}",
            grants[0]["id"].as_str().unwrap()
        ))
    };

    let revoke = request
        .header(header::COOKIE, &session)
        .header(header::ORIGIN, ORIGIN)
        .body(Body::empty())
        .unwrap();

    assert_eq!(
        app.clone().oneshot(revoke).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );

    let browser = Request::get("/api/user/me")
        .header(header::COOKIE, &session)
        .body(Body::empty())
        .unwrap();

    assert_eq!(
        app.clone().oneshot(browser).await.unwrap().status(),
        if everywhere {
            StatusCode::UNAUTHORIZED
        } else {
            StatusCode::OK
        }
    );

    assert_eq!(
        app.oneshot(profile()).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn admin_scopes_are_rejected_at_consent_for_members() {
    let app = build_app().await;
    let verifier = "admin-scope-member-rejection-verifier-0123456789";
    let challenge = code_challenge_s256(verifier);

    let authorize = Request::get(format!(
        "/authorize?response_type=code&client_id=canopy-cli&redirect_uri={}&resource={}&scope=api%3Aadmin%3Aread&state=admin-deny&code_challenge={challenge}&code_challenge_method=S256",
        urlencoding_minimal(REDIRECT_URI),
        urlencoding_minimal(&format!("{ORIGIN}/api")),
    ))
    .body(Body::empty())
    .unwrap();

    let response = app.clone().oneshot(authorize).await.unwrap();

    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let txn = response.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .strip_prefix("/oauth/consent?txn=")
        .unwrap()
        .to_owned();

    let binding_cookie = response.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();

    let session = cookie(uuid::Uuid::from_u128(2));

    let consent = Request::get(format!("/api/oauth/consent?txn={txn}"))
        .header(header::COOKIE, format!("{session}; {binding_cookie}"))
        .body(Body::empty())
        .unwrap();

    let response = app.oneshot(consent).await.unwrap();

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn signed_in_first_party_authorize_redirects_directly_without_consent() {
    let app = build_app().await;
    let verifier = "first-party-direct-authorize-verifier-0123456789";
    let challenge = code_challenge_s256(verifier);
    let resource = urlencoding_minimal(&format!("{ORIGIN}/api"));
    let redirect = urlencoding_minimal(REDIRECT_URI);
    let session = cookie(uuid::Uuid::from_u128(2));

    let authorize = Request::get(format!(
        "/authorize?response_type=code&client_id=canopy-desktop&redirect_uri={redirect}&code_challenge={challenge}&code_challenge_method=S256&scope=api%3Aread&state=direct-1&resource={resource}"
    ))
    .header(header::COOKIE, session)
    .body(Body::empty())
    .unwrap();

    let response = app.oneshot(authorize).await.unwrap();

    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let location = response.headers()[header::LOCATION].to_str().unwrap();

    assert!(location.starts_with(&format!("{REDIRECT_URI}?")));
    assert!(location.contains("code="));
    assert!(location.contains("state=direct-1"));
}
