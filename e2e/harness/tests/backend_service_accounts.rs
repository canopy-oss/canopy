//! Live backend E2E tests for service accounts, scoped API tokens, inbound webhooks, and typed API client.

use canopy_e2e::TestStack;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

#[tokio::test]
async fn service_accounts_tokens_scopes_webhooks_and_typed_client() {
    let stack = TestStack::start().await.expect("start e2e stack");
    let alice = stack.login("acme", "alice").await.unwrap();
    let charlie = stack.login("acme", "charlie").await.unwrap();

    // Members cannot create service accounts.
    let member_attempt = charlie
        .post_json(
            "/api/service-accounts",
            &json!({ "display_name": "Nope", "role": "member" }),
        )
        .await
        .unwrap();
    assert_eq!(member_attempt.status(), StatusCode::FORBIDDEN);

    // 1. Create, list, get, update a service account.
    let created_sa = alice
        .post_json(
            "/api/service-accounts",
            &json!({
                "display_name": "CI Automation",
                "description": "Initial description",
                "role": "admin",
            }),
        )
        .await
        .unwrap();
    assert_eq!(created_sa.status(), StatusCode::CREATED);

    let sa: Value = created_sa.json().await.unwrap();
    let sa_id: Uuid = sa["id"].as_str().unwrap().parse().unwrap();

    let listed: Value = alice
        .get("/api/service-accounts")
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        listed["service_accounts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == sa_id.to_string())
    );

    let fetched: Value = alice
        .get(&format!("/api/service-accounts/{sa_id}"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(fetched["display_name"], "CI Automation");

    let patched = alice
        .patch_json(
            &format!("/api/service-accounts/{sa_id}"),
            &json!({
                "display_name": "CI Automation v2",
                "clear_description": true,
            }),
        )
        .await
        .unwrap();
    assert_eq!(patched.status(), StatusCode::OK);

    let patched_json: Value = patched.json().await.unwrap();
    assert_eq!(patched_json["display_name"], "CI Automation v2");
    assert!(patched_json.get("description").is_none());

    // 2. Mint a read-only token and verify scope enforcement.
    let ro_resp = alice
        .post_json(
            &format!("/api/service-accounts/{sa_id}/tokens"),
            &json!({ "name": "readonly", "scopes": ["api:read"] }),
        )
        .await
        .unwrap();
    assert_eq!(ro_resp.status(), StatusCode::CREATED);

    let ro_json: Value = ro_resp.json().await.unwrap();
    let ro_id = ro_json["id"].as_str().unwrap().to_owned();
    let ro_token = ro_json["token"].as_str().unwrap().to_owned();

    let ro_client = stack.client().with_bearer(&ro_token);
    assert_eq!(
        ro_client.get("/api/user/me").await.unwrap().status(),
        StatusCode::OK,
    );
    assert_eq!(
        ro_client
            .post_json("/api/groups", &json!({ "name": "Blocked", "users": [] }))
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN,
    );

    // 3. Mint an admin token and verify the generated `canopy-api-client` against the live server.
    let admin_resp = alice
        .post_json(
            &format!("/api/service-accounts/{sa_id}/tokens"),
            &json!({
                "name": "admin",
                "scopes": ["api:read", "api:write", "api:admin:read", "api:admin:write"],
            }),
        )
        .await
        .unwrap();
    let admin_json: Value = admin_resp.json().await.unwrap();
    let admin_token = admin_json["token"].as_str().unwrap().to_owned();
    let admin_client = stack.client().with_bearer(&admin_token);

    let typed = admin_client.typed_api_client().unwrap();
    let typed_me = typed.me().await.unwrap().into_inner();
    assert_eq!(typed_me.user_id, sa_id);

    let tok_list = typed
        .list_service_account_tokens(&sa_id)
        .await
        .unwrap()
        .into_inner();
    assert_eq!(tok_list.tokens.len(), 2);

    // Revoke the read-only token and confirm it stops working.
    let revoke = alice
        .delete(&format!("/api/service-accounts/{sa_id}/tokens/{ro_id}"))
        .await
        .unwrap();
    assert_eq!(revoke.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        ro_client.get("/api/user/me").await.unwrap().status(),
        StatusCode::UNAUTHORIZED,
    );

    // 4. Create a Todo space via workspace RPC, attach an inbound webhook to `create`, and fire it.
    let root_id = stack.root_plugin_instance_id(&admin_client).await.unwrap();

    let space_resp = admin_client
        .invoke_rpc(
            root_id,
            "create",
            json!({
                "name": "Webhook Todos",
                "plugin_name": "@canopy/plugin-todo",
            }),
            None,
        )
        .await
        .unwrap();
    assert_eq!(space_resp.status(), StatusCode::OK);

    let space_json: Value = space_resp.json().await.unwrap();
    let todo_instance_id: Uuid = space_json["data"]["plugin"]["instance_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    let created_wh = alice
        .post_json(
            &format!("/api/service-accounts/{sa_id}/webhooks"),
            &json!({
                "name": "create-todo-hook",
                "plugin_instance_id": todo_instance_id,
                "function": "create",
            }),
        )
        .await
        .unwrap();
    assert_eq!(created_wh.status(), StatusCode::CREATED);

    let wh_json: Value = created_wh.json().await.unwrap();
    let wh_id = wh_json["id"].as_str().unwrap().to_owned();
    let wh_token = wh_json["token"].as_str().unwrap().to_owned();

    let listed_wh: Value = alice
        .get(&format!("/api/service-accounts/{sa_id}/webhooks"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listed_wh["webhooks"].as_array().unwrap().len(), 1);

    // Trigger POST /webhooks/{token} anonymously (no session/bearer needed; token is the credential).
    let trigger = stack
        .client()
        .post_json(
            &format!("/webhooks/{wh_token}"),
            &json!({ "title": "Task from inbound webhook" }),
        )
        .await
        .unwrap();
    assert_eq!(trigger.status(), StatusCode::OK);

    let trigger_json: Value = trigger.json().await.unwrap();
    assert_eq!(trigger_json["title"], "Task from inbound webhook");

    // Verify task persisted via RPC `list`.
    let todos: Value = admin_client
        .invoke_rpc(todo_instance_id, "list", json!({}), None)
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        todos["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["title"] == "Task from inbound webhook")
    );

    // Delete webhook and confirm trigger now fails.
    let del_wh = alice
        .delete(&format!("/api/service-accounts/{sa_id}/webhooks/{wh_id}"))
        .await
        .unwrap();
    assert_eq!(del_wh.status(), StatusCode::NO_CONTENT);

    let trigger_after_del = stack
        .client()
        .post_json(
            &format!("/webhooks/{wh_token}"),
            &json!({ "title": "Should fail" }),
        )
        .await
        .unwrap();
    assert_eq!(trigger_after_del.status(), StatusCode::NOT_FOUND);

    // 5. Delete service account and verify its admin token is revoked.
    let del_sa = alice
        .delete(&format!("/api/service-accounts/{sa_id}"))
        .await
        .unwrap();
    assert_eq!(del_sa.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        admin_client.get("/api/user/me").await.unwrap().status(),
        StatusCode::UNAUTHORIZED,
    );
}
