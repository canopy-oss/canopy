use std::sync::Arc;

use axum::{
    Extension, Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use canopy_server_repositories::{
    tenant::{AuthConfig, NewTenant, TenantId, TenantOidcConfig, TenantRepository},
    users::{Profile, UserId, UserRepository},
};
use canopy_server_repositories_seaorm::{
    SeaOrmOAuthRepository, SeaOrmPendingOAuthAuthorizationRepository, SeaOrmTenantRepository,
    SeaOrmUserRepository, connect, migrate,
};
use canopy_services::oauth::{
    AuthorizationServer, CanopyOAuthSubject, MockClientMetadataResolver, OAuthConfig,
    OAuthConsentError, OAuthConsentService, OAuthResourceService,
};
use http_body_util::BodyExt;
use oauth_as::pkce::code_challenge_s256;
use rmcp::model::ProtocolVersion;
use tower::ServiceExt;
use uuid::Uuid;

use crate::routes::{
    auth::cookies::AuthCookies, extractors::origin::RequestOrigins, oauth as oauth_routes,
};

const ORIGIN: &str = "https://canopy.example.com";
const CLIENT_ID: &str = "https://client.example.com/oauth/client.json";
const REDIRECT_URI: &str = "http://127.0.0.1:41234/callback";

async fn build_app() -> (Router, Arc<OAuthConsentService>, TenantId, UserId) {
    let db = connect("sqlite::memory:").await.unwrap();

    migrate(&db).await.unwrap();

    let tenants = Arc::new(SeaOrmTenantRepository::new(db.clone()));
    let users = Arc::new(SeaOrmUserRepository::new(db.clone()));
    let oauth_repository = SeaOrmOAuthRepository::new(db.clone());
    let pending_oauth_repository = Arc::new(SeaOrmPendingOAuthAuthorizationRepository::new(db));

    let tenant = tenants
        .create(NewTenant {
            slug: "acme".parse().unwrap(),
            auth: AuthConfig::Oidc(TenantOidcConfig {
                issuer_url: "https://idp.example.com".into(),
                client_id: "canopy".into(),
                client_secret: "secret".into(),
                redirect_uri: "https://canopy.example.com/api/auth/callback".into(),
                max_age_seconds: None,
            }),
        })
        .await
        .unwrap();

    let user = users
        .create(
            tenant.id,
            Profile {
                display_name: "Grace Hopper".into(),
                email: "grace@acme.example".into(),
                email_verified: true,
                avatar_url: None,
            },
        )
        .await
        .unwrap();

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
            "redirect_uris": ["http://127.0.0.1:8080/callback"],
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
        config.clone(),
        server.clone(),
        pending_oauth_repository,
        users.clone(),
        tenants.clone(),
        Arc::new(resolver),
    ));

    let oauth_resource = Arc::new(OAuthResourceService::new(
        config,
        server.clone(),
        users,
        tenants,
    ));

    let origins = RequestOrigins::new(Some(ORIGIN.into()));

    let app = Router::new()
        .merge(oauth_routes::router(server, oauth_consent.clone()))
        .merge(super::router(oauth_resource, origins))
        .layer(Extension(AuthCookies::Secure));

    (app, oauth_consent, tenant.id, user.id)
}

#[tokio::test]
async fn unauthenticated_mcp_request_returns_protected_resource_challenge() {
    let (app, _, _, _) = build_app().await;

    let request = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::HOST, "canopy.example.com")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .body(Body::from(
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        ))
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let challenge = response
        .headers()
        .get(header::WWW_AUTHENTICATE)
        .unwrap()
        .to_str()
        .unwrap();

    assert_eq!(
        challenge,
        format!(
            "Bearer resource_metadata=\"{ORIGIN}/.well-known/oauth-protected-resource\", scope=\"mcp:access\""
        )
    );
}

#[tokio::test]
async fn disallowed_mcp_origin_returns_forbidden_before_bearer_auth() {
    let (app, _, _, _) = build_app().await;

    let request = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::HOST, "canopy.example.com")
        .header(header::ORIGIN, "https://evil.example.com")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        ))
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn legacy_mcp_protocol_version_is_rejected() {
    let (app, _, _, _) = build_app().await;

    let request = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::HOST, "canopy.example.com")
        .header("mcp-protocol-version", "2025-03-26")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        ))
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn malformed_token_form_returns_oauth_json_error() {
    let (app, _, _, _) = build_app().await;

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
    let (app, _, _, _) = build_app().await;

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

#[tokio::test]
async fn oauth_discovery_token_mcp_tool_call_scope_narrowing_and_revocation_work_end_to_end() {
    let (app, oauth_authz, tenant_id, user_id) = build_app().await;

    // 1. Check RFC 9728 and RFC 8414 discovery endpoints.
    let prm_response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/.well-known/oauth-protected-resource")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(prm_response.status(), StatusCode::OK);

    let prm_body: serde_json::Value =
        serde_json::from_slice(&prm_response.into_body().collect().await.unwrap().to_bytes())
            .unwrap();

    assert_eq!(prm_body["resource"], format!("{ORIGIN}/mcp"));
    assert_eq!(prm_body["authorization_servers"][0], ORIGIN);

    let as_response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/.well-known/oauth-authorization-server")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(as_response.status(), StatusCode::OK);

    let as_body: serde_json::Value =
        serde_json::from_slice(&as_response.into_body().collect().await.unwrap().to_bytes())
            .unwrap();

    assert_eq!(as_body["client_id_metadata_document_supported"], true);
    assert_eq!(
        as_body["authorization_response_iss_parameter_supported"],
        true
    );
    assert_eq!(
        as_body["authorization_endpoint"],
        format!("{ORIGIN}/authorize")
    );
    assert_eq!(as_body["token_endpoint"], format!("{ORIGIN}/token"));
    assert_eq!(as_body["revocation_endpoint"], format!("{ORIGIN}/revoke"));

    // 2. Start authorization via GET /authorize.
    let verifier = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let challenge = code_challenge_s256(verifier);

    let authorize_uri = format!(
        "/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&scope={}&resource={}&state=xyz",
        urlencoding_minimal(CLIENT_ID),
        urlencoding_minimal(REDIRECT_URI),
        challenge,
        urlencoding_minimal("mcp:access mcp:read"),
        urlencoding_minimal(&format!("{ORIGIN}/mcp")),
    );

    let auth_response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&authorize_uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(auth_response.status(), StatusCode::SEE_OTHER);

    let location = auth_response
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();

    let txn_str = location.strip_prefix("/oauth/consent?txn=").unwrap();
    let txn_id: Uuid = txn_str.parse().unwrap();

    let set_cookie = auth_response
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap();

    let binding_prefix = format!("__Host-canopy_oauth_{txn_str}=");

    let browser_binding = set_cookie
        .strip_prefix(&binding_prefix)
        .unwrap()
        .split(';')
        .next()
        .unwrap();

    // 3. Review consent bound to session_id; different session cannot approve.
    let session_id = Uuid::new_v4();
    let subject = CanopyOAuthSubject::new(tenant_id, user_id);

    let details = oauth_authz
        .get_consent_details(txn_id, browser_binding, subject, session_id)
        .await
        .unwrap();

    assert_eq!(details.redirect_host, "127.0.0.1:41234");
    assert!(details.redirect_is_loopback);

    assert!(matches!(
        oauth_authz
            .approve_authorization(txn_id, browser_binding, subject, Uuid::new_v4())
            .await,
        Err(OAuthConsentError::SessionChanged)
    ));

    let approved = oauth_authz
        .approve_authorization(txn_id, browser_binding, subject, session_id)
        .await
        .unwrap();

    assert!(
        approved
            .location
            .contains(&format!("iss={}", urlencoding_minimal(ORIGIN)))
    );

    let code = approved
        .location
        .split("code=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_owned();

    // 4. Exchange authorization code at POST /token.
    let token_form = format!(
        "grant_type=authorization_code&code={}&redirect_uri={}&client_id={}&code_verifier={}&resource={}",
        code,
        urlencoding_minimal(REDIRECT_URI),
        urlencoding_minimal(CLIENT_ID),
        verifier,
        urlencoding_minimal(&format!("{ORIGIN}/mcp")),
    );

    let token_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/token")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(token_form))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(token_response.status(), StatusCode::OK);

    let token_body: serde_json::Value = serde_json::from_slice(
        &token_response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();

    let access_token = token_body["access_token"].as_str().unwrap().to_owned();
    let refresh_token = token_body["refresh_token"].as_str().unwrap().to_owned();

    // 5. Call tools/call canopy_whoami on POST /mcp using the opaque Bearer token.
    let mcp_call = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "canopy_whoami",
            "arguments": {},
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": ProtocolVersion::LATEST.as_str(),
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });

    let mcp_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, "canopy.example.com")
                .header(header::AUTHORIZATION, format!("Bearer {access_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header("mcp-protocol-version", ProtocolVersion::LATEST.as_str())
                .header("mcp-method", "tools/call")
                .header("mcp-name", "canopy_whoami")
                .body(Body::from(mcp_call.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();

    let status = mcp_response.status();
    let mcp_bytes = mcp_response.into_body().collect().await.unwrap().to_bytes();
    let mcp_text = String::from_utf8(mcp_bytes.to_vec()).unwrap();

    assert_eq!(status, StatusCode::OK, "{mcp_text}");
    assert!(mcp_text.contains(&tenant_id.to_string()), "{mcp_text}");
    assert!(mcp_text.contains(&user_id.to_string()), "{mcp_text}");

    // 6. Narrow scope via refresh_token -> mcp:read only -> /mcp returns 403 insufficient_scope.
    let refresh_form = format!(
        "grant_type=refresh_token&refresh_token={}&client_id={}&scope=mcp:read",
        refresh_token,
        urlencoding_minimal(CLIENT_ID),
    );

    let narrowed_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/token")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(refresh_form))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(narrowed_response.status(), StatusCode::OK);

    let narrowed_body: serde_json::Value = serde_json::from_slice(
        &narrowed_response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();

    let narrowed_access = narrowed_body["access_token"].as_str().unwrap().to_owned();
    let next_refresh = narrowed_body["refresh_token"].as_str().unwrap().to_owned();

    let insufficient = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, "canopy.example.com")
                .header(header::AUTHORIZATION, format!("Bearer {narrowed_access}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header("mcp-protocol-version", ProtocolVersion::LATEST.as_str())
                .header("mcp-method", "tools/call")
                .header("mcp-name", "canopy_whoami")
                .body(Body::from(mcp_call.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(insufficient.status(), StatusCode::FORBIDDEN);
    assert!(
        insufficient
            .headers()
            .get(header::WWW_AUTHENTICATE)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("error=\"insufficient_scope\"")
    );

    // 7. Client-bound revocation: wrong client_id does not revoke; owning client_id revokes.
    let wrong_client_revoke = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/revoke")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "token={next_refresh}&client_id={}",
                    urlencoding_minimal("https://other.example.com/client.json")
                )))
                .unwrap(),
        )
        .await
        .unwrap();

    assert!(
        matches!(
            wrong_client_revoke.status(),
            StatusCode::OK | StatusCode::UNAUTHORIZED | StatusCode::BAD_REQUEST
        ),
        "unexpected status: {}",
        wrong_client_revoke.status()
    );

    // Original access token still works because wrong client didn't revoke the grant.
    let still_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, "canopy.example.com")
                .header(header::AUTHORIZATION, format!("Bearer {access_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header("mcp-protocol-version", ProtocolVersion::LATEST.as_str())
                .header("mcp-method", "tools/call")
                .header("mcp-name", "canopy_whoami")
                .body(Body::from(mcp_call.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(still_ok.status(), StatusCode::OK);

    // Owning client revokes -> immediate 401 invalid_token.
    let owning_revoke = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/revoke")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "token={next_refresh}&client_id={}",
                    urlencoding_minimal(CLIENT_ID)
                )))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(owning_revoke.status(), StatusCode::OK);

    let post_revoke = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, "canopy.example.com")
                .header(header::AUTHORIZATION, format!("Bearer {access_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header("mcp-protocol-version", ProtocolVersion::LATEST.as_str())
                .header("mcp-method", "tools/call")
                .header("mcp-name", "canopy_whoami")
                .body(Body::from(mcp_call.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(post_revoke.status(), StatusCode::UNAUTHORIZED);
    assert!(
        post_revoke
            .headers()
            .get(header::WWW_AUTHENTICATE)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("error=\"invalid_token\"")
    );
}

fn urlencoding_minimal(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());

    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            other => {
                use std::fmt::Write;
                let _ = write!(&mut encoded, "%{other:02X}");
            }
        }
    }

    encoded
}
