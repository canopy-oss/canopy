use std::sync::Arc;

use axum::{
    Extension, Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use canopy_api_client::types::{ConsentDecision, ConsentDecisionResponse, ConsentLoginRequest};
use canopy_server_repositories::{
    tenant::{MockTenantRepository, TenantId},
    users::{MockUserRepository, UserId},
};
use canopy_server_repositories_seaorm::{
    SeaOrmOAuthRepository, SeaOrmPendingLoginRepository, SeaOrmPendingOAuthAuthorizationRepository,
    connect, migrate,
};
use canopy_services::authn::{
    AuthenticationService, AuthenticationServiceConfig, BearerAuthService, MockOidcProviderCache,
    OidcProviderMetadata,
    oauth::{
        AuthorizationServer, CanopyOAuthSubject, MockClientMetadataResolver, OAuthConfig,
        OAuthConsentError, OAuthConsentService, OAuthLoginCompletion, OAuthResourceService,
    },
};
use http_body_util::BodyExt;
use oauth_as::pkce::code_challenge_s256;
use tower::ServiceExt;

use crate::routes::auth::cookies::AuthCookies;

use super::{RequestOrigins, consent_router, router};
use crate::routes::extractors::session::tests::{cookie, scoped_tenant};

const ORIGIN: &str = "https://canopy.example.com";
const CLIENT_ID: &str = "https://client.example.com/oauth/client.json";
const REDIRECT_URI: &str = "http://127.0.0.1:41234/callback";

struct TestHarness {
    app: Router,
    oauth_consent: Arc<OAuthConsentService>,
    tenant_id: TenantId,
    user_id: UserId,
}

async fn build_app() -> Router {
    build_harness().await.app
}

async fn build_harness() -> TestHarness {
    let db = connect("sqlite::memory:").await.unwrap();

    migrate(&db).await.unwrap();

    let tenants_db = canopy_server_repositories_seaorm::SeaOrmTenantRepository::new(db.clone());
    let users_db = canopy_server_repositories_seaorm::SeaOrmUserRepository::new(db.clone());
    let session_repo =
        Arc::new(canopy_server_repositories_seaorm::SeaOrmSessionRepository::new(db.clone()));
    let pending_login_repo = Arc::new(SeaOrmPendingLoginRepository::new(db.clone()));
    let cookie_user_id = uuid::Uuid::from_u128(2);
    let now = chrono::Utc::now();

    let mut tenant_tx = canopy_server_repositories::tenant::TenantRepository::begin_create(
        &tenants_db,
        canopy_server_repositories::tenant::NewTenant {
            slug: "acme".parse().unwrap(),
            auth: canopy_server_repositories::tenant::AuthConfig::Oidc(
                canopy_server_repositories::tenant::TenantOidcConfig {
                    issuer_url: "https://idp.example".into(),
                    client_id: "canopy".into(),
                    client_secret: "secret".into(),
                    redirect_uri: format!("{ORIGIN}/api/auth/callback"),
                    max_age_seconds: None,
                },
            ),
        },
    )
    .await
    .unwrap();

    tenant_tx
        .set_root_plugin_instance(
            uuid::Uuid::nil().into(),
            canopy_server_repositories::plugin::NewPluginInstance {
                plugin: "@canopy/plugin-workspace".parse().unwrap(),
                parent: None,
                config: canopy_protocol::JsonObject::new(),
                metadata: canopy_protocol::JsonObject::new(),
            },
        )
        .await
        .unwrap();

    let tenant = tenant_tx.commit().await.unwrap();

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
        if url.as_str() == "https://antigravity.google/oauth/client-metadata.json" {
            return Ok(serde_json::json!({
                "client_id": url.as_str(),
                "client_name": "Google Antigravity",
                "client_uri": "https://antigravity.google",
                "redirect_uris": ["https://antigravity.google/oauth-callback"],
                "grant_types": ["authorization_code", "refresh_token"],
                "response_types": ["code"],
                "token_endpoint_auth_method": "none"
            })
            .to_string()
            .into_bytes());
        }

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
    let tenant_id = tenant.id;
    let user_id = user.id;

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

    let acme_tenant = tenant.clone();

    tenants.expect_get().returning(move |id| {
        if id == acme_tenant.id {
            Ok(Some(acme_tenant.clone()))
        } else {
            Ok(None)
        }
    });

    let acme_by_slug = tenant.clone();

    tenants.expect_get_by_slug().returning(move |slug| {
        if slug.as_ref() == "acme" {
            Ok(Some(acme_by_slug.clone()))
        } else {
            Ok(None)
        }
    });

    let mut provider_cache = MockOidcProviderCache::new();

    provider_cache.expect_get().returning(|issuer| {
        if issuer != "https://idp.example" {
            return None;
        }

        let metadata: OidcProviderMetadata = serde_json::from_value(serde_json::json!({
            "issuer": "https://idp.example",
            "authorization_endpoint": "https://idp.example/authorize",
            "token_endpoint": "https://idp.example/token",
            "jwks_uri": "https://idp.example/keys",
            "response_types_supported": ["code"],
            "subject_types_supported": ["public"],
            "id_token_signing_alg_values_supported": ["EdDSA"],
            "code_challenge_methods_supported": ["S256"]
        }))
        .unwrap();

        Some(metadata)
    });

    let users = Arc::new(users);
    let tenants = Arc::new(tenants);
    let accounts = canopy_services::authn::AccountVerifier::new(users.clone(), tenants.clone());

    let sessions = Arc::new(
        canopy_services::authn::SessionService::new(
            session_repo,
            accounts.clone(),
            canopy_services::authn::SessionConfig::default(),
        )
        .unwrap(),
    );

    let auth = Arc::new(AuthenticationService::new(
        users.clone(),
        tenants,
        pending_login_repo,
        sessions.clone(),
        Arc::new(canopy_services::object_storage::MockObjectStorage::new()),
        Arc::new(provider_cache),
        Arc::new(canopy_services::authn::MockPasskeyLoginStarter::new()),
        AuthenticationServiceConfig::default(),
    ));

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

    let app = router(server, oauth_consent.clone())
        .merge(Router::from(
            crate::routes::auth::router().with_state(origins.clone()),
        ))
        .merge(Router::from(consent_router().with_state(origins)))
        .merge(Router::from(
            crate::routes::user::router().with_state(user_service),
        ))
        .layer(Extension(resources))
        .layer(Extension(bearer))
        .layer(Extension(auth))
        .layer(Extension(oauth_consent.clone()))
        .layer(Extension(sessions))
        .layer(Extension(scoped_tenant()))
        .layer(Extension(AuthCookies::Secure));

    TestHarness {
        app,
        oauth_consent,
        tenant_id,
        user_id,
    }
}

fn cookie_value<'a>(cookie: &'a str, name: &str) -> &'a str {
    cookie
        .strip_prefix(&format!("{name}="))
        .unwrap_or_else(|| panic!("expected cookie {name}, got {cookie}"))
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
            .header(header::COOKIE, cookie)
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

    let cleared: Vec<&str> = denied
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| value.to_str().unwrap())
        .collect();

    assert_eq!(cleared.len(), 1);

    assert!(
        cleared[0].starts_with(&format!("__Host-canopy_oauth_{txn}="))
            && cleared[0].contains("Max-Age=0")
    );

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
    let harness = build_harness().await;
    let app = harness.app;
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
        .unwrap()
        .to_owned();

    let binding = response.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();

    // Unauthenticated consent request returns 401 until OIDC login completes.
    let unauthenticated_review = Request::get(format!("/api/oauth/consent?txn={txn}"))
        .header(header::COOKIE, &binding)
        .body(Body::empty())
        .unwrap();

    assert_eq!(
        app.clone()
            .oneshot(unauthenticated_review)
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    // Tenant selection on /oauth/consent starts an OAuth-bound OIDC login.
    let consent_login = ConsentLoginRequest {
        txn: txn.parse().unwrap(),
        tenant_slug: "acme".into(),
    };

    let login_response = app
        .clone()
        .oneshot(
            Request::post("/api/oauth/consent/login")
                .header(header::ORIGIN, ORIGIN)
                .header(header::COOKIE, &binding)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&consent_login).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(login_response.status(), StatusCode::OK);

    let login_body: serde_json::Value = serde_json::from_slice(
        &login_response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();

    assert!(
        login_body["authorization_url"]
            .as_str()
            .unwrap()
            .starts_with("https://idp.example/authorize?")
    );

    // Complete OIDC login for the pending CLI transaction (no web session cookie needed).
    let raw_binding = cookie_value(&binding, &format!("__Host-canopy_oauth_{txn}"));

    let completion = harness
        .oauth_consent
        .complete_oauth_login(
            txn.parse().unwrap(),
            raw_binding,
            CanopyOAuthSubject::new(harness.tenant_id, harness.user_id),
        )
        .await
        .unwrap();

    assert!(matches!(
        completion,
        OAuthLoginCompletion::RequiresConsent { .. }
    ));

    let review = Request::get(format!("/api/oauth/consent?txn={txn}"))
        .header(header::COOKIE, &binding)
        .body(Body::empty())
        .unwrap();

    assert_eq!(json_response(&app, review).await["client_id"], "canopy-cli");

    let approve = Request::post("/api/oauth/consent/decision")
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, &binding)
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

    let session = cookie(uuid::Uuid::from_u128(2));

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
    let harness = build_harness().await;
    let app = harness.app;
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

    let raw_binding = cookie_value(&binding_cookie, &format!("__Host-canopy_oauth_{txn}"));

    harness
        .oauth_consent
        .complete_oauth_login(
            txn.parse().unwrap(),
            raw_binding,
            CanopyOAuthSubject::new(harness.tenant_id, harness.user_id),
        )
        .await
        .unwrap();

    let consent = Request::get(format!("/api/oauth/consent?txn={txn}"))
        .header(header::COOKIE, &binding_cookie)
        .body(Body::empty())
        .unwrap();

    let response = app.clone().oneshot(consent).await.unwrap();

    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let approve = Request::post("/api/oauth/consent/decision")
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, &binding_cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::json!({"txn": txn, "approved": true}).to_string(),
        ))
        .unwrap();

    assert_eq!(
        app.oneshot(approve).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn authorize_with_tenant_redirects_directly_to_idp_and_auto_approves_first_party() {
    let harness = build_harness().await;
    let app = harness.app;
    let verifier = "first-party-direct-authorize-verifier-0123456789";
    let challenge = code_challenge_s256(verifier);
    let resource = urlencoding_minimal(&format!("{ORIGIN}/api"));
    let redirect = urlencoding_minimal(REDIRECT_URI);

    let authorize = Request::get(format!(
        "/authorize?response_type=code&client_id=canopy-desktop&redirect_uri={redirect}&code_challenge={challenge}&code_challenge_method=S256&scope=api%3Aread&state=direct-1&resource={resource}&tenant=acme"
    ))
    .body(Body::empty())
    .unwrap();

    let response = app.clone().oneshot(authorize).await.unwrap();

    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(response.headers()[header::REFERRER_POLICY], "no-referrer");
    assert_eq!(response.headers()[header::X_FRAME_OPTIONS], "DENY");

    assert_eq!(
        response.headers()[header::CONTENT_SECURITY_POLICY],
        "frame-ancestors 'none'"
    );

    let location = response.headers()[header::LOCATION].to_str().unwrap();

    assert!(
        location.starts_with("https://idp.example/authorize?"),
        "expected direct IdP redirect, got {location}"
    );

    let set_cookies: Vec<&str> = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| value.to_str().unwrap().split(';').next().unwrap())
        .collect();

    assert_eq!(set_cookies.len(), 2);

    let oauth_cookie = set_cookies
        .iter()
        .find(|cookie| cookie.starts_with("__Host-canopy_oauth_"))
        .expect("expected oauth binding cookie");

    assert!(
        set_cookies
            .iter()
            .any(|cookie| cookie.starts_with("__Host-canopy_login_"))
    );

    let (oauth_name, oauth_binding) = oauth_cookie.split_once('=').unwrap();

    let txn: uuid::Uuid = oauth_name
        .strip_prefix("__Host-canopy_oauth_")
        .unwrap()
        .parse()
        .unwrap();

    // Completing OIDC login for first-party non-admin auto-approves directly to redirect_uri.
    let OAuthLoginCompletion::Approved(approved) = harness
        .oauth_consent
        .complete_oauth_login(
            txn,
            oauth_binding,
            CanopyOAuthSubject::new(harness.tenant_id, harness.user_id),
        )
        .await
        .unwrap()
    else {
        panic!("expected first-party non-admin login to auto-approve");
    };

    assert!(approved.location.starts_with(&format!("{REDIRECT_URI}?")));
    assert!(approved.location.contains("code="));
    assert!(approved.location.contains("state=direct-1"));

    // Admin scopes on first-party clients still redirect to IdP, but never auto-approve on callback.
    let admin_request = Request::get(format!(
        "/authorize?response_type=code&client_id=canopy-desktop&redirect_uri={redirect}&code_challenge={challenge}&code_challenge_method=S256&scope=api%3Aadmin%3Aread&state=admin-1&resource={resource}&tenant=acme"
    ))
    .body(Body::empty())
    .unwrap();

    let admin_response = app.clone().oneshot(admin_request).await.unwrap();

    assert_eq!(admin_response.status(), StatusCode::SEE_OTHER);

    let admin_oauth_cookie = admin_response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| value.to_str().unwrap().split(';').next().unwrap())
        .find(|cookie| cookie.starts_with("__Host-canopy_oauth_"))
        .unwrap();

    let (admin_oauth_name, admin_oauth_binding) = admin_oauth_cookie.split_once('=').unwrap();

    let admin_txn: uuid::Uuid = admin_oauth_name
        .strip_prefix("__Host-canopy_oauth_")
        .unwrap()
        .parse()
        .unwrap();

    let admin_completion = harness
        .oauth_consent
        .complete_oauth_login(
            admin_txn,
            admin_oauth_binding,
            CanopyOAuthSubject::new(harness.tenant_id, harness.user_id),
        )
        .await
        .unwrap();

    assert!(matches!(
        admin_completion,
        OAuthLoginCompletion::RequiresConsent { .. }
    ));

    // Unknown tenant redirects error back to the validated client redirect_uri.
    let unknown_tenant = Request::get(format!(
        "/authorize?response_type=code&client_id=canopy-desktop&redirect_uri={redirect}&code_challenge={challenge}&code_challenge_method=S256&scope=api%3Aread&state=unknown-1&resource={resource}&tenant=other"
    ))
    .body(Body::empty())
    .unwrap();

    let unknown_response = app.clone().oneshot(unknown_tenant).await.unwrap();

    assert_eq!(unknown_response.status(), StatusCode::SEE_OTHER);

    let unknown_location = unknown_response.headers()[header::LOCATION]
        .to_str()
        .unwrap();

    assert!(unknown_location.starts_with(&format!("{REDIRECT_URI}?")));
    assert!(unknown_location.contains("error=access_denied"));
    assert!(unknown_location.contains("state=unknown-1"));

    assert_eq!(
        unknown_response
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .count(),
        0
    );

    // Duplicate tenant parameter and prefetch requests are rejected.
    let duplicate_tenant = Request::get(format!(
        "/authorize?response_type=code&client_id=canopy-desktop&redirect_uri={redirect}&code_challenge={challenge}&code_challenge_method=S256&scope=api%3Aread&state=dup-1&resource={resource}&tenant=acme&tenant=other"
    ))
    .body(Body::empty())
    .unwrap();

    assert_eq!(
        app.clone()
            .oneshot(duplicate_tenant)
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );

    let prefetch = Request::get(format!(
        "/authorize?response_type=code&client_id=canopy-desktop&redirect_uri={redirect}&code_challenge={challenge}&code_challenge_method=S256&scope=api%3Aread&state=prefetch-1&resource={resource}&tenant=acme"
    ))
    .header("sec-purpose", "prefetch")
    .body(Body::empty())
    .unwrap();

    assert_eq!(
        app.oneshot(prefetch).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );

    // Completing OAuth login with a mismatched requested tenant fails with TenantMismatch.
    let started = harness
        .oauth_consent
        .start_authorization(
            canopy_services::authn::oauth::CanopyAuthorizationRequest::from_pairs(vec![
                ("response_type".into(), "code".into()),
                ("client_id".into(), "canopy-desktop".into()),
                ("redirect_uri".into(), REDIRECT_URI.into()),
                ("code_challenge".into(), challenge),
                ("code_challenge_method".into(), "S256".into()),
                ("scope".into(), "api:read".into()),
                ("resource".into(), format!("{ORIGIN}/api")),
            ]),
            Some("other".parse().unwrap()),
        )
        .await
        .unwrap();

    assert!(matches!(
        harness
            .oauth_consent
            .complete_oauth_login(
                started.transaction_id,
                &started.browser_binding,
                CanopyOAuthSubject::new(harness.tenant_id, harness.user_id),
            )
            .await,
        Err(OAuthConsentError::TenantMismatch)
    ));
}

#[tokio::test]
async fn cimd_client_without_declared_scope_authorizes_mcp_access_and_exchanges_code() {
    let harness = build_harness().await;
    let app = harness.app;
    let client_id = "https://antigravity.google/oauth/client-metadata.json";
    let redirect_uri = "https://antigravity.google/oauth-callback";
    let verifier = "antigravity-mcp-cimd-pkce-verifier-0123456789abcdef";
    let challenge = code_challenge_s256(verifier);
    let resource = format!("{ORIGIN}/mcp");

    let authorize_uri = format!(
        "/authorize?client_id={}&code_challenge={challenge}&code_challenge_method=S256&redirect_uri={}&resource={}&response_type=code&scope=mcp%3Aaccess&state=ag-state-1",
        urlencoding_minimal(client_id),
        urlencoding_minimal(redirect_uri),
        urlencoding_minimal(&resource),
    );

    let response = app
        .clone()
        .oneshot(Request::get(authorize_uri).body(Body::empty()).unwrap())
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let txn = response.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .strip_prefix("/oauth/consent?txn=")
        .expect("expected redirect to /oauth/consent")
        .to_owned();

    let binding_cookie = response.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();

    let raw_binding = cookie_value(&binding_cookie, &format!("__Host-canopy_oauth_{txn}"));

    let completion = harness
        .oauth_consent
        .complete_oauth_login(
            txn.parse().unwrap(),
            raw_binding,
            CanopyOAuthSubject::new(harness.tenant_id, harness.user_id),
        )
        .await
        .unwrap();

    assert!(matches!(
        completion,
        OAuthLoginCompletion::RequiresConsent { .. }
    ));

    let consent = json_response(
        &app,
        Request::get(format!("/api/oauth/consent?txn={txn}"))
            .header(header::COOKIE, &binding_cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;

    assert_eq!(consent["client_name"], "Google Antigravity");
    assert_eq!(consent["scopes"], serde_json::json!(["mcp:access"]));

    let decision = json_response(
        &app,
        Request::post("/api/oauth/consent/decision")
            .header(header::ORIGIN, ORIGIN)
            .header(header::COOKIE, &binding_cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::json!({"txn": txn, "approved": true}).to_string(),
            ))
            .unwrap(),
    )
    .await;

    let callback_location = decision["redirect_url"].as_str().unwrap();

    assert!(callback_location.starts_with(&format!("{redirect_uri}?")));
    assert!(callback_location.contains("state=ag-state-1"));

    let code = callback_location
        .split_once("code=")
        .unwrap()
        .1
        .split('&')
        .next()
        .unwrap();

    let token_response = json_response(
        &app,
        Request::post("/token")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(format!(
                "grant_type=authorization_code&client_id={}&code={code}&redirect_uri={}&code_verifier={verifier}&resource={}",
                urlencoding_minimal(client_id),
                urlencoding_minimal(redirect_uri),
                urlencoding_minimal(&resource),
            )))
            .unwrap(),
    )
    .await;

    assert_eq!(token_response["token_type"], "Bearer");
    assert_eq!(token_response["scope"], "mcp:access");
    assert!(token_response["access_token"].as_str().is_some());
}
