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
use canopy_services::oauth::{
    AuthorizationServer, MockClientMetadataResolver, OAuthConfig, OAuthConsentService,
};
use http_body_util::BodyExt;
use oauth_as::pkce::code_challenge_s256;
use tower::ServiceExt;

use crate::routes::auth::cookies::AuthCookies;

use super::{RequestOrigins, consent_router, router};
use crate::routes::extractors::session::tests::{claims, token, verifier};

const ORIGIN: &str = "https://canopy.example.com";
const CLIENT_ID: &str = "https://client.example.com/oauth/client.json";
const REDIRECT_URI: &str = "http://127.0.0.1:41234/callback";

async fn build_app() -> Router {
    let db = connect("sqlite::memory:").await.unwrap();

    migrate(&db).await.unwrap();

    let oauth_repository = SeaOrmOAuthRepository::new(db.clone());
    let pending_oauth_repository = Arc::new(SeaOrmPendingOAuthAuthorizationRepository::new(db));

    let config = OAuthConfig::builder(ORIGIN)
        .allowed_resource(format!("{ORIGIN}/mcp"))
        .supported_scopes(["mcp:access", "mcp:read"])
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

    let server = Arc::new(AuthorizationServer::new(
        config.to_server_config(),
        oauth_repository,
    ));

    let oauth_consent = Arc::new(OAuthConsentService::new(
        config,
        server.clone(),
        pending_oauth_repository,
        Arc::new(MockUserRepository::new()),
        Arc::new(MockTenantRepository::new()),
        Arc::new(resolver),
    ));

    let origins = RequestOrigins::new(Some(ORIGIN.parse().unwrap()));

    router(server, oauth_consent.clone())
        .merge(Router::from(consent_router().with_state(origins)))
        .layer(Extension(oauth_consent))
        .layer(Extension(verifier()))
        .layer(Extension(AuthCookies::Secure))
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
            .header(header::AUTHORIZATION, format!("Bearer {}", token(claims())))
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
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();

    assert_eq!(body, serde_json::json!({}));

    let decision: ConsentDecisionResponse = serde_json::from_value(body).unwrap();

    assert!(decision.redirect_url.is_none());
}
