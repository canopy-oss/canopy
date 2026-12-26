//! Live backend E2E tests for users, photos, personal API tokens, groups CRUD, and RBAC.

use canopy_e2e::TestStack;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

#[tokio::test]
async fn users_profile_photo_personal_tokens_and_groups_crud() {
    let stack = TestStack::start().await.expect("start e2e stack");

    let alice = stack.login("acme", "alice").await.unwrap();
    let bob = stack.login("acme", "bob").await.unwrap();
    let charlie = stack.login("acme", "charlie").await.unwrap();
    let beta_alice = stack.login("beta", "alice").await.unwrap();

    // 1. GET /api/user/me and GET /api/users/{id} and POST /api/users/batch.
    let me: Value = alice
        .get("/api/user/me")
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let alice_id: Uuid = me["user_id"].as_str().unwrap().parse().unwrap();
    assert_eq!(alice_id, stack.acme.alice_owner_id);

    let got_bob = alice
        .get(&format!("/api/users/{}", stack.acme.bob_admin_id))
        .await
        .unwrap();
    assert_eq!(got_bob.status(), StatusCode::OK);

    let bob_profile: Value = got_bob.json().await.unwrap();
    assert_eq!(bob_profile["display_name"], "Bob Builder");

    let batch_resp = alice
        .post_json(
            "/api/users/batch",
            &json!({
                "user_ids": [stack.acme.alice_owner_id, stack.acme.bob_admin_id, stack.acme.charlie_member_id]
            }),
        )
        .await
        .unwrap();
    assert_eq!(batch_resp.status(), StatusCode::OK);

    let batch_json: Value = batch_resp.json().await.unwrap();
    assert_eq!(batch_json["users"].as_array().unwrap().len(), 3);

    // Cross-tenant user lookup must not leak `acme` users to `beta`.
    let cross_tenant_user = beta_alice
        .get(&format!("/api/users/{}", stack.acme.alice_owner_id))
        .await
        .unwrap();
    assert_eq!(cross_tenant_user.status(), StatusCode::NOT_FOUND);

    // 2. GET /api/users/{id}/photo serves the PNG synced from the embedded OIDC IdP.
    let photo = alice
        .get(&format!("/api/users/{alice_id}/photo"))
        .await
        .unwrap();
    assert_eq!(photo.status(), StatusCode::OK);
    assert_eq!(photo.headers()["content-type"], "image/png");

    let photo_bytes = photo.bytes().await.unwrap();
    assert!(photo_bytes.starts_with(b"\x89PNG"));

    // 3. Personal API tokens: create, list, authenticate as Bearer, revoke, verify 401.
    let created_tok = alice
        .post_json(
            "/api/user/me/tokens",
            &json!({
                "name": "e2e-personal",
                "scopes": ["api:read", "api:write"],
            }),
        )
        .await
        .unwrap();
    assert_eq!(created_tok.status(), StatusCode::CREATED);

    let tok_json: Value = created_tok.json().await.unwrap();
    let tok_id = tok_json["id"].as_str().unwrap().to_owned();
    let raw_tok = tok_json["token"].as_str().unwrap().to_owned();

    let tok_list: Value = alice
        .get("/api/user/me/tokens")
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        tok_list["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == tok_id)
    );

    let bearer = stack.client().with_bearer(&raw_tok);
    let bearer_me: Value = bearer
        .get("/api/user/me")
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bearer_me["user_id"], alice_id.to_string());

    let revoked = alice
        .delete(&format!("/api/user/me/tokens/{tok_id}"))
        .await
        .unwrap();
    assert_eq!(revoked.status(), StatusCode::NO_CONTENT);

    assert_eq!(
        bearer.get("/api/user/me").await.unwrap().status(),
        StatusCode::UNAUTHORIZED,
    );

    // 4. Groups CRUD + RBAC enforcement.
    let forbidden_create = charlie
        .post_json(
            "/api/groups",
            &json!({ "name": "Unauthorized", "users": [stack.acme.charlie_member_id] }),
        )
        .await
        .unwrap();
    assert_eq!(forbidden_create.status(), StatusCode::FORBIDDEN);

    let create_group = bob
        .post_json(
            "/api/groups",
            &json!({
                "name": "Engineering",
                "users": [stack.acme.alice_owner_id, stack.acme.bob_admin_id],
            }),
        )
        .await
        .unwrap();
    assert_eq!(create_group.status(), StatusCode::CREATED);

    let group: Value = create_group.json().await.unwrap();
    let group_id = group["id"].as_str().unwrap().to_owned();
    assert_eq!(group["name"], "Engineering");

    // Members cannot list admin group rosters.
    assert_eq!(
        charlie.get("/api/groups").await.unwrap().status(),
        StatusCode::FORBIDDEN,
    );

    let list_groups: Value = bob.get("/api/groups").await.unwrap().json().await.unwrap();
    assert!(
        list_groups["groups"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["id"] == group_id)
    );

    let got_group: Value = alice
        .get(&format!("/api/groups/{group_id}"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(got_group["users"].as_array().unwrap().len(), 2);

    let updated = alice
        .put_json(
            &format!("/api/groups/{group_id}"),
            &json!({
                "name": "Platform Engineering",
                "users": [stack.acme.alice_owner_id, stack.acme.charlie_member_id],
            }),
        )
        .await
        .unwrap();
    assert_eq!(updated.status(), StatusCode::OK);

    let updated_json: Value = updated.json().await.unwrap();
    assert_eq!(updated_json["name"], "Platform Engineering");

    // Cross-tenant group access must fail.
    let cross_tenant_group = beta_alice
        .get(&format!("/api/groups/{group_id}"))
        .await
        .unwrap();
    assert_eq!(cross_tenant_group.status(), StatusCode::NOT_FOUND);

    let deleted = alice
        .delete(&format!("/api/groups/{group_id}"))
        .await
        .unwrap();
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);

    assert_eq!(
        alice
            .get(&format!("/api/groups/{group_id}"))
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND,
    );
}
