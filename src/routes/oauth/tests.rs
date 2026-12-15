use std::sync::Arc;

use axum::{
    Extension, Router,
    body::Body,
    http::{Request, StatusCode, header},
};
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

use super::router;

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

    router(server, oauth_consent).layer(Extension(AuthCookies::Secure))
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
