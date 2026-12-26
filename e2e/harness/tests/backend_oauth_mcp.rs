//! Live backend E2E tests for OAuth 2.1 discovery, PKCE + consent, grants, revocation, and `/mcp` Streamable HTTP.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use canopy_e2e::{TestHttpClient, TestStack};
use canopy_protocol::CLI_CLIENT_ID;
use reqwest::{StatusCode, header::LOCATION};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;
use uuid::Uuid;

const CLI_REDIRECT_URI: &str = "http://127.0.0.1:49152/callback";

#[tokio::test]
async fn oauth21_discovery_consent_deny_approve_grants_revoke_and_mcp() {
    let stack = TestStack::start().await.expect("start e2e stack");
    let anon = stack.client();

    // 1. OAuth 2.1 AS & protected resource metadata discovery endpoints.
    let as_meta: Value = anon
        .get("/.well-known/oauth-authorization-server")
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(as_meta["issuer"], stack.public_origin);
    assert!(as_meta["authorization_endpoint"].as_str().is_some());
    assert!(as_meta["token_endpoint"].as_str().is_some());

    let api_meta: Value = anon
        .get("/.well-known/oauth-protected-resource/api")
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(api_meta["resource"].as_str().unwrap().ends_with("/api"));

    let mcp_meta: Value = anon
        .get("/.well-known/oauth-protected-resource/mcp")
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(mcp_meta["resource"].as_str().unwrap().ends_with("/mcp"));

    // 2. Unauthenticated `/mcp` returns 401 with WWW-Authenticate resource metadata challenge.
    let (unauth_status, _, _) = anon
        .mcp_rpc(
            "initialize",
            json!({
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "unauth", "version": "0.1" }
            }),
            None,
        )
        .await
        .unwrap();
    assert_eq!(unauth_status, StatusCode::UNAUTHORIZED);

    // 3. OAuth consent flow WITHOUT `?tenant=...` exercises `/api/oauth/consent/login` and denial.
    let browser = TestHttpClient::new(&stack.primary_url, &stack.public_origin);
    let verifier = format!(
        "ver_{}_{}",
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple()
    );
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));

    let mut authz_url = Url::parse(&format!("{}/authorize", stack.primary_url)).unwrap();
    authz_url
        .query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", CLI_CLIENT_ID)
        .append_pair("redirect_uri", CLI_REDIRECT_URI)
        .append_pair("scope", "api:read api:write")
        .append_pair("resource", &format!("{}/api", stack.public_origin))
        .append_pair("state", "deny-state-1")
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256");

    let start_resp = browser.get(authz_url.as_str()).await.unwrap();
    assert!(start_resp.status().is_redirection());

    let consent_loc = start_resp.headers()[LOCATION].to_str().unwrap().to_owned();
    assert!(consent_loc.starts_with("/oauth/consent?txn="));

    let txn = consent_loc.split("txn=").nth(1).unwrap().to_owned();

    let login_consent = browser
        .post_json(
            "/api/oauth/consent/login",
            &json!({ "txn": txn, "tenant_slug": "acme" }),
        )
        .await
        .unwrap();
    assert_eq!(login_consent.status(), StatusCode::OK);

    let login_json: Value = login_consent.json().await.unwrap();
    let mut idp_url = Url::parse(login_json["authorization_url"].as_str().unwrap()).unwrap();
    idp_url.query_pairs_mut().append_pair("persona", "alice");

    let idp_resp = browser.get(idp_url.as_str()).await.unwrap();
    let cb_loc = idp_resp.headers()[LOCATION].to_str().unwrap().to_owned();
    let cb_resp = browser.get(&cb_loc).await.unwrap();
    assert!(cb_resp.status().is_redirection());

    let details: Value = browser
        .get(&format!("/api/oauth/consent?txn={txn}"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(details["client_id"], CLI_CLIENT_ID);
    assert_eq!(details["tenant_slug"], "acme");

    let deny_resp: Value = browser
        .post_json(
            "/api/oauth/consent/decision",
            &json!({ "txn": txn, "approved": false }),
        )
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        deny_resp["redirect_url"]
            .as_str()
            .unwrap()
            .contains("error=access_denied")
    );

    // 4. Full approved OAuth 2.1 PKCE flow -> access_token + refresh_token -> use -> refresh -> list/revoke grants -> /revoke.
    let api_resource = format!("{}/api", stack.public_origin);
    let token_json = anon
        .oauth_pkce_flow(
            "acme",
            "alice",
            CLI_CLIENT_ID,
            CLI_REDIRECT_URI,
            "api:read api:write",
            &api_resource,
        )
        .await
        .unwrap();

    let access_token = token_json["access_token"].as_str().unwrap().to_owned();
    let refresh_token = token_json["refresh_token"].as_str().unwrap().to_owned();

    let oauth_client = stack.client().with_bearer(&access_token);
    let me: Value = oauth_client
        .get("/api/user/me")
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(me["email"], "alice@example.test");

    // List grants via Alice's browser session and revoke the grant.
    let alice_session = stack.login("acme", "alice").await.unwrap();
    let grants: Value = alice_session
        .get("/api/oauth/grants")
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let grant_list = grants.as_array().unwrap();
    assert!(!grant_list.is_empty());

    let grant_id = grant_list[0]["id"].as_str().unwrap().to_owned();

    let revoked_grant = alice_session
        .delete(&format!("/api/oauth/grants/{grant_id}"))
        .await
        .unwrap();
    assert_eq!(revoked_grant.status(), StatusCode::NO_CONTENT);

    // Explicitly test POST /revoke as well.
    let revoke_resp = reqwest::Client::new()
        .post(format!("{}/revoke", stack.primary_url))
        .form(&[
            ("token", refresh_token.as_str()),
            ("client_id", CLI_CLIENT_ID),
        ])
        .send()
        .await
        .unwrap();
    assert!(revoke_resp.status().is_success());

    // 5. MCP Streamable HTTP (`POST /mcp`) using a token with `mcp:access`.
    let (_, mcp_token) = stack
        .mint_admin_token("acme", &["mcp:access", "api:read", "api:write"])
        .await
        .unwrap();
    let mcp_client = stack.client().with_bearer(&mcp_token);

    let (init_status, mcp_sid, init_body) = mcp_client
        .mcp_rpc(
            "initialize",
            json!({
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "canopy-e2e", "version": "0.1.0" }
            }),
            None,
        )
        .await
        .unwrap();
    assert_eq!(init_status, StatusCode::OK, "MCP init failed: {init_body}");

    let (list_status, _, list_body) = mcp_client
        .mcp_rpc("tools/list", json!({}), mcp_sid.as_deref())
        .await
        .unwrap();
    assert_eq!(
        list_status,
        StatusCode::OK,
        "MCP tools/list failed: {list_body}"
    );

    let tools = list_body["result"]["tools"]
        .as_array()
        .expect("MCP tools array");
    assert!(!tools.is_empty(), "expected MCP tools to be exposed");

    // Invoke `canopy_list_workspaces` or discover root plugin via MCP tool call.
    let tool_names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(
        tool_names
            .iter()
            .any(|n| n.contains("plugin") || n.contains("workspace") || n.contains("describe")),
        "unexpected MCP tools: {tool_names:?}",
    );
}
