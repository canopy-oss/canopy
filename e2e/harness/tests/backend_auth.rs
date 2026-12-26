//! Live backend E2E tests for health, OIDC auth, sessions, passkey HTTP routes, and embedded web assets.

use canopy_e2e::{TestStack, ZeroconfStack};
use reqwest::{
    Method, StatusCode,
    header::{HeaderMap, HeaderValue, IF_NONE_MATCH, ORIGIN, SET_COOKIE},
};
use serde_json::{Value, json};

#[tokio::test]
async fn health_oidc_sessions_logout_and_tenant_isolation() {
    let stack = TestStack::start().await.expect("start e2e stack");
    let anon = stack.client();

    // 1. Health check.
    let health = anon.get("/api/health").await.unwrap();
    assert_eq!(health.status(), StatusCode::OK);

    // 2. Rejects unknown and disabled tenants, and cross-origin POSTs.
    let missing_tenant = anon
        .post_empty("/api/auth/login?tenant_slug=nonexistent")
        .await
        .unwrap();
    assert_eq!(missing_tenant.status(), StatusCode::NOT_FOUND);

    let disabled_tenant = anon
        .post_empty("/api/auth/login?tenant_slug=disabled-tenant")
        .await
        .unwrap();
    assert_eq!(disabled_tenant.status(), StatusCode::FORBIDDEN);

    let mut bad_origin = HeaderMap::new();
    bad_origin.insert(ORIGIN, HeaderValue::from_static("https://evil.example"));

    let csrf_rejected = anon
        .send_raw(
            Method::POST,
            "/api/auth/login?tenant_slug=acme",
            bad_origin,
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(csrf_rejected.status(), StatusCode::FORBIDDEN);

    // 3. Unscoped `/api/auth/callback` is rejected (must be `/t/{slug}/api/auth/callback`)
    // and unauthenticated `/api/user/me` returns 401.
    let unscoped_cb = anon
        .get("/api/auth/callback?state=abc&code=123")
        .await
        .unwrap();
    assert_eq!(unscoped_cb.status(), StatusCode::NOT_FOUND);

    let unauth = anon.get("/t/acme/api/user/me").await.unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 4. Full OIDC login creates two independent sessions for Alice in `acme`.
    let alice_s1 = stack.login("acme", "alice").await.unwrap();
    let alice_s2 = stack.login("acme", "alice").await.unwrap();

    let me1: Value = alice_s1
        .get("/api/user/me")
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(me1["email"], "alice@example.test");
    assert_eq!(me1["role"], "owner");

    // 5. Session cookie scoped to `/t/acme/` cannot authenticate against `/t/beta/`.
    let wrong_tenant = alice_s1.get("/t/beta/api/user/me").await.unwrap();
    assert_eq!(wrong_tenant.status(), StatusCode::UNAUTHORIZED);

    // 6. Single-session logout revokes only `alice_s1`; `alice_s2` remains valid.
    let logout_resp = alice_s1.post_empty("/api/auth/logout").await.unwrap();
    assert_eq!(logout_resp.status(), StatusCode::NO_CONTENT);
    assert!(
        logout_resp
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .any(|v| v.to_str().unwrap_or("").contains("Max-Age=0"))
    );

    let me1_after = alice_s1.get("/api/user/me").await.unwrap();
    assert_eq!(me1_after.status(), StatusCode::UNAUTHORIZED);

    let me2_still_ok = alice_s2.get("/api/user/me").await.unwrap();
    assert_eq!(me2_still_ok.status(), StatusCode::OK);

    // 7. Create a third session, then `logout-everywhere` revokes both `alice_s2` and `alice_s3`.
    let alice_s3 = stack.login("acme", "alice").await.unwrap();

    let everywhere = alice_s2
        .post_empty("/api/auth/logout-everywhere")
        .await
        .unwrap();
    assert_eq!(everywhere.status(), StatusCode::NO_CONTENT);

    assert_eq!(
        alice_s2.get("/api/user/me").await.unwrap().status(),
        StatusCode::UNAUTHORIZED,
    );

    assert_eq!(
        alice_s3.get("/api/user/me").await.unwrap().status(),
        StatusCode::UNAUTHORIZED,
    );
}

#[tokio::test]
async fn zeroconf_passkey_routes_and_embedded_web_assets() {
    let stack = ZeroconfStack::start(true)
        .await
        .expect("start zeroconf stack");
    let anon = stack.client();

    // 1. Embedded web shell & WASM runtime assets with security headers and ETag 304.
    let index = anon.get("/").await.unwrap();
    assert_eq!(index.status(), StatusCode::OK);
    assert_eq!(index.headers()["x-frame-options"], "DENY");
    assert!(
        index.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("frame-ancestors 'none'")
    );

    let consent_page = anon.get("/oauth/consent").await.unwrap();
    assert_eq!(consent_page.status(), StatusCode::OK);

    for tenant_path in ["/t/default/", "/t/default"] {
        let tenant_page = anon.get(tenant_path).await.unwrap();
        assert_eq!(
            tenant_page.status(),
            StatusCode::OK,
            "expected web shell for {tenant_path}",
        );
    }

    for asset in [
        "/nsh-web/shell.js",
        "/nsh-web/nsh.js",
        "/nsh-web/nsh.wasm",
        "/nsh-web/canopy_app_web_bridge.js",
        "/nsh-web/canopy_app_web_bridge_bg.wasm",
    ] {
        let resp = anon.get(asset).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "expected 200 for {asset}");

        if let Some(etag) = resp.headers().get("etag").cloned() {
            let mut headers = HeaderMap::new();
            headers.insert(IF_NONE_MATCH, etag);

            let revalidated = anon
                .send_raw(Method::GET, asset, headers, None, None)
                .await
                .unwrap();

            assert_eq!(
                revalidated.status(),
                StatusCode::NOT_MODIFIED,
                "expected 304 for {asset}",
            );
        }
    }

    // 3. Passkey setup link HTML + register/start challenge issuance.
    let setup_resp = anon.get(&stack.setup_url).await.unwrap();
    assert_eq!(setup_resp.status(), StatusCode::OK);

    let token = stack
        .setup_url
        .split("token=")
        .nth(1)
        .expect("setup link contains token");

    let reg_start = anon
        .post_json(
            "/api/auth/passkey/register/start",
            &json!({ "token": token }),
        )
        .await
        .unwrap();
    assert_eq!(reg_start.status(), StatusCode::OK);

    let reg_json: Value = reg_start.json().await.unwrap();
    assert!(reg_json["challenge_id"].as_str().is_some());
    assert!(
        reg_json["options"]["publicKey"]["rp"]["id"]
            .as_str()
            .is_some()
    );

    // 4. Passkey login page route and invalid-challenge handling on login/start.
    let login_start = anon
        .post_empty("/api/auth/login?tenant_slug=default")
        .await
        .unwrap();
    assert_eq!(login_start.status(), StatusCode::OK);

    let login_json: Value = login_start.json().await.unwrap();
    let passkey_url = login_json["authorization_url"]
        .as_str()
        .expect("passkey authorization_url");

    assert!(passkey_url.contains("/auth/passkey?state="));

    let passkey_page = anon.get(passkey_url).await.unwrap();
    assert_eq!(passkey_page.status(), StatusCode::OK);

    let bad_login = anon
        .post_json(
            "/api/auth/passkey/login/start",
            &json!({ "state": "invalid-state-token" }),
        )
        .await
        .unwrap();
    assert!(bad_login.status().is_client_error());
}
