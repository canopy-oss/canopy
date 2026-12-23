use chrono::{Duration, Utc};
use uuid::Uuid;

use crate::authn::oauth::{MockClientMetadataResolver, MockOAuthServer, OAuthServerError};

use super::*;

const ISSUER: &str = "https://canopy.example.com";
const API: &str = "https://canopy.example.com/api";
const MCP: &str = "https://canopy.example.com/mcp";
const METADATA: &str = "https://client.example.com/oauth/client.json";

fn config() -> OAuthConfig {
    OAuthConfig::builder(ISSUER)
        .resource_scopes(MCP, ["mcp:access"])
        .resource_scopes(API, ["api:read", "api:write"])
        .supported_scopes(["mcp:access", "api:read", "api:write"])
        .default_scope("mcp:access")
        .build()
}

fn request(id: &str) -> CanopyAuthorizationRequest {
    CanopyAuthorizationRequest::from_pairs(vec![("client_id".into(), id.into())])
}

#[tokio::test]
async fn native_requests_reuse_the_registered_first_party_clients() {
    let resolver = MockClientMetadataResolver::new();
    let server = MockOAuthServer::new();

    for (client_id, expected_name) in [
        ("canopy-cli", "Canopy CLI"),
        ("canopy-desktop", "Canopy Desktop"),
        ("canopy-mobile", "Canopy Mobile"),
    ] {
        let name = request(client_id)
            .prepare_client(&config(), &resolver, &server)
            .await
            .unwrap();

        assert_eq!(name, expected_name);
    }
}

#[tokio::test]
async fn rejects_missing_or_invalid_client_ids_before_fetching_metadata() {
    let resolver = MockClientMetadataResolver::new();

    for request in [
        CanopyAuthorizationRequest::from_pairs(vec![]),
        request(""),
        request("CANOPY-CLI"),
        request("canopy-cli-extra"),
        request("http://client.example.com/client.json"),
    ] {
        assert!(matches!(
            request
                .prepare_client(&config(), &resolver, &MockOAuthServer::new())
                .await,
            Err(OAuthConsentError::InvalidClientId)
        ));
    }
}

#[tokio::test]
async fn resolves_external_client_metadata_and_applies_default_scopes() {
    let mut resolver = MockClientMetadataResolver::new();

    resolver.expect_fetch().once().returning(|url, limit| {
        assert_eq!(url.as_str(), METADATA);
        assert_eq!(limit, config().cimd_policy().max_document_bytes);

        Ok(serde_json::to_vec(&serde_json::json!({
            "client_id": METADATA,
            "client_name": "Example",
            "redirect_uris": ["https://client.example.com/callback"],
            "scope": "mcp:access",
            "token_endpoint_auth_method": "none"
        }))
        .unwrap())
    });

    let mut server = MockOAuthServer::new();

    server.expect_register_client().once().returning(|client| {
        assert_eq!(client.client_id.as_str(), METADATA);

        assert_eq!(
            client.default_scopes,
            ScopeSet::parse("mcp:access").unwrap()
        );

        Ok(())
    });

    let name = request(METADATA)
        .prepare_client(&config(), &resolver, &server)
        .await
        .unwrap();

    assert_eq!(name, "Example");
}

#[tokio::test]
async fn resolves_cimd_document_without_scope_field() {
    let antigravity_id = "https://antigravity.google/oauth/client-metadata.json";
    let mut resolver = MockClientMetadataResolver::new();

    resolver.expect_fetch().once().returning(move |url, _| {
        assert_eq!(url.as_str(), antigravity_id);

        Ok(serde_json::to_vec(&serde_json::json!({
            "client_id": antigravity_id,
            "client_name": "Google Antigravity",
            "client_uri": "https://antigravity.google",
            "logo_uri": "https://antigravity.google/assets/image/brand/antigravity-icon__full-color.png",
            "redirect_uris": ["https://antigravity.google/oauth-callback"],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none"
        }))
        .unwrap())
    });

    let mut server = MockOAuthServer::new();

    server.expect_register_client().once().returning(|client| {
        assert!(client.allowed_scopes.contains("mcp:access"));
        assert!(client.default_scopes.contains("mcp:access"));

        Ok(())
    });

    let name = request(antigravity_id)
        .prepare_client(&config(), &resolver, &server)
        .await
        .unwrap();

    assert_eq!(name, "Google Antigravity");
}

#[tokio::test]
async fn rejects_invalid_metadata() {
    let mut resolver = MockClientMetadataResolver::new();

    resolver
        .expect_fetch()
        .once()
        .returning(|_, _| Ok(b"{}".to_vec()));

    assert!(matches!(
        request(METADATA)
            .prepare_client(&config(), &resolver, &MockOAuthServer::new())
            .await,
        Err(OAuthConsentError::InvalidClientMetadata)
    ));
}

#[test]
fn only_supplies_a_default_for_omitted_resources() {
    let defaulted = request(METADATA).with_default_resource(&config());

    assert_eq!(defaulted.resource, [MCP]);

    let explicit = CanopyAuthorizationRequest::from_pairs(vec![
        ("resource".into(), API.into()),
        ("resource".into(), MCP.into()),
    ])
    .with_default_resource(&config());

    assert_eq!(explicit.resource, [API, MCP]);

    let no_default = request(METADATA).with_default_resource(&OAuthConfig::builder(ISSUER).build());

    assert!(no_default.resource.is_empty());
}

#[test]
fn requires_one_resource_with_matching_scopes() {
    for (resources, scopes, allowed) in [
        (vec![API], "api:read api:write", true),
        (vec![MCP], "mcp:access", true),
        (vec![API], "mcp:access", false),
        (vec![MCP], "api:write", false),
        (vec![API], "api:read mcp:access", false),
        (vec![MCP], "api:read mcp:access", false),
        (vec![], "api:read", false),
        (vec![API, MCP], "api:read", false),
    ] {
        let resources: Vec<_> = resources.into_iter().map(String::from).collect();
        let scopes = ScopeSet::parse(scopes).unwrap();

        let result = CanopyAuthorizationRequest::check_scopes(
            &config(),
            "https://client.example.com/callback",
            Some("req-state"),
            &resources,
            &scopes,
        );

        if allowed {
            result.unwrap();
        } else {
            let Err(OAuthConsentError::AuthorizationRedirectError { location }) = result else {
                panic!("expected redirect error, got {result:?}");
            };

            assert!(location.starts_with("https://client.example.com/callback?"));
            assert!(location.contains("error=invalid_scope"));
            assert!(location.contains("state=req-state"));
            assert!(location.contains("iss=https%3A%2F%2Fcanopy.example.com"));
        }
    }
}

#[test]
fn restores_the_reviewed_request_and_preserves_redirect_explicitness() {
    let now = Utc::now();

    for explicit in [true, false] {
        let pending = PendingOAuthAuthorization {
            id: Uuid::new_v4(),
            client_id: "canopy-cli".into(),
            client_name: "Canopy CLI".into(),
            redirect_uri: "http://127.0.0.1:51342/callback".into(),
            redirect_uri_was_explicit: explicit,
            state: Some("original-state".into()),
            code_challenge: "challenge".into(),
            resource: API.into(),
            scopes: vec!["api:read".into(), "api:write".into()],
            browser_binding_hash: String::new(),
            requested_tenant_slug: None,
            reviewed_tenant_id: None,
            reviewed_user_id: None,
            created_at: now,
            expires_at: now + Duration::minutes(5),
        };

        let request = CanopyAuthorizationRequest::from(pending).0;

        assert_eq!(request.response_type.as_deref(), Some("code"));
        assert_eq!(request.client_id.as_deref(), Some("canopy-cli"));

        assert_eq!(
            request.redirect_uri.as_deref(),
            explicit.then_some("http://127.0.0.1:51342/callback")
        );

        assert_eq!(request.scope.as_deref(), Some("api:read api:write"));
        assert_eq!(request.state.as_deref(), Some("original-state"));
        assert_eq!(request.code_challenge.as_deref(), Some("challenge"));
        assert_eq!(request.code_challenge_method.as_deref(), Some("S256"));
        assert_eq!(request.resource, [API]);
    }
}

#[tokio::test]
async fn preserves_protocol_error_redirects() {
    let mut server = MockOAuthServer::new();

    server
        .expect_validate_authorization_request()
        .once()
        .returning(|request| {
            assert_eq!(request.resource, [MCP]);

            Err(OAuthServerError::Redirect {
                location: "https://client.example.com/callback?error=invalid_scope".into(),
            })
        });

    let result = request(METADATA).validate(&config(), &server).await;

    assert!(matches!(
        result,
        Err(OAuthConsentError::AuthorizationRedirectError { location })
            if location == "https://client.example.com/callback?error=invalid_scope"
    ));
}
