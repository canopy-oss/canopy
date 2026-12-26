//! Live backend E2E tests for plugins CRUD, asset serving, QuickJS RPC execution, idempotency, and root switching.

use canopy_e2e::{TestStack, build_synthetic_plugin_tgz};
use reqwest::{
    Method, StatusCode,
    header::{HeaderMap, IF_NONE_MATCH},
};
use serde_json::{Value, json};
use uuid::Uuid;

const CUSTOM_SERVER_JS: &str = r#"
export function describe() {
  return {
    description: "Synthetic E2E Echo Plugin",
    methods: [
      {
        name: "echo",
        description: "Echoes a message and increments a counter",
        input_schema: {
          type: "object",
          properties: {
            message: { type: "string" }
          },
          required: ["message"]
        }
      }
    ],
    events: []
  };
}

export async function invoke(ctx, fn, args) {
  if (fn === "echo") {
    const existing = await ctx.runtime.getObject({ collectionKey: "counters", rangeKey: "hits" });
    const count = (existing?.value?.count ?? 0) + 1;

    await ctx.runtime.putObject({
      key: { collectionKey: "counters", rangeKey: "hits" },
      value: { count }
    });

    return { echoed: args.message, count };
  }

  throw { code: "not_found", message: "unknown method" };
}
"#;

const CUSTOM_FRONTEND_JS: &str = r#"
export default function () { return null; }
"#;

#[tokio::test]
async fn plugins_lifecycle_assets_rpc_idempotency_and_root_plugin() {
    let stack = TestStack::start().await.expect("start e2e stack");
    let alice = stack.login("acme", "alice").await.unwrap();

    // 1. List default plugins synced on startup.
    let plugins_json: Value = alice
        .get("/api/plugins")
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let names: Vec<&str> = plugins_json["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["name"].as_str())
        .collect();

    for expected in [
        "@canopy/plugin-workspace",
        "@canopy/plugin-chat",
        "@canopy/plugin-todo",
        "@canopy/plugin-document",
    ] {
        assert!(
            names.contains(&expected),
            "missing default plugin {expected}"
        );
    }

    // 2. Client bootstrap, describe_plugin, list_instance_users.
    let root_id = stack.root_plugin_instance_id(&alice).await.unwrap();

    let described: Value = alice
        .get(&format!("/api/rpc/{root_id}"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(described["plugin"]["name"], "@canopy/plugin-workspace");
    assert!(!described["methods"].as_array().unwrap().is_empty());

    let inst_users: Value = alice
        .get(&format!("/api/rpc/{root_id}/users"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(inst_users["users"].as_array().unwrap().len() >= 4);

    // 3. Static plugin asset serving + ETag/cache headers.
    let asset = alice
        .get("/plugins/@canopy/plugin-workspace/files/frontend.js")
        .await
        .unwrap();
    assert_eq!(asset.status(), StatusCode::OK);

    let etag = asset.headers().get("etag").cloned();
    let cache_control = asset
        .headers()
        .get("cache-control")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let js_body = asset.text().await.unwrap();
    assert!(!js_body.is_empty());
    assert!(etag.is_some(), "expected ETag header on plugin asset");

    if let Some(etag) = etag
        && cache_control != "no-store"
    {
        let mut headers = HeaderMap::new();
        headers.insert(IF_NONE_MATCH, etag);

        let not_modified = alice
            .send_raw(
                Method::GET,
                "/plugins/@canopy/plugin-workspace/files/frontend.js",
                headers,
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(not_modified.status(), StatusCode::NOT_MODIFIED);
    }

    // 4. Invoke workspace RPCs: create folder + create todo space + idempotent replay.
    let folder_resp: Value = alice
        .invoke_rpc(root_id, "create_folder", json!({ "name": "Roadmap" }), None)
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let folder_id = folder_resp["data"]["id"].as_str().unwrap().to_owned();

    let idem_key = format!("idem-{}", Uuid::new_v4().simple());

    let create_first = alice
        .invoke_rpc(
            root_id,
            "create",
            json!({
                "name": "Sprint Tasks",
                "plugin_name": "@canopy/plugin-todo",
                "folder_id": folder_id,
            }),
            Some(&idem_key),
        )
        .await
        .unwrap();
    assert_eq!(create_first.status(), StatusCode::OK);

    let first_json: Value = create_first.json().await.unwrap();
    let first_instance = first_json["data"]["plugin"]["instance_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Replaying the same Idempotency-Key returns the exact same instance without creating a duplicate.
    let create_replay = alice
        .invoke_rpc(
            root_id,
            "create",
            json!({
                "name": "Sprint Tasks",
                "plugin_name": "@canopy/plugin-todo",
                "folder_id": folder_id,
            }),
            Some(&idem_key),
        )
        .await
        .unwrap();
    assert_eq!(create_replay.status(), StatusCode::OK);

    let replay_json: Value = create_replay.json().await.unwrap();
    assert_eq!(replay_json["data"]["plugin"]["instance_id"], first_instance);

    // 5. Upload a custom plugin `.tgz` (POST /api/plugins), set it as root (PUT /api/tenant/root-plugin), invoke it.
    let archive =
        build_synthetic_plugin_tgz("@e2e/echo", "0.1.0", CUSTOM_SERVER_JS, CUSTOM_FRONTEND_JS)
            .unwrap();

    let install = alice
        .send_raw(
            Method::POST,
            "/api/plugins",
            HeaderMap::new(),
            Some(archive),
            Some("application/gzip"),
        )
        .await
        .unwrap();
    assert_eq!(install.status(), StatusCode::CREATED);

    let set_root = alice
        .put_json(
            "/api/tenant/root-plugin",
            &json!({ "name": "@e2e/echo", "config": {} }),
        )
        .await
        .unwrap();
    assert_eq!(set_root.status(), StatusCode::OK);

    let new_root_json: Value = set_root.json().await.unwrap();
    let echo_root_id: Uuid = new_root_json["instance_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    let echo_resp: Value = alice
        .invoke_rpc(
            echo_root_id,
            "echo",
            json!({ "message": "hello-quickjs" }),
            None,
        )
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(echo_resp["data"]["echoed"], "hello-quickjs");
    assert_eq!(echo_resp["data"]["count"], 1);

    // Restore workspace root plugin.
    let restore = alice
        .put_json(
            "/api/tenant/root-plugin",
            &json!({ "name": "@canopy/plugin-workspace", "config": {} }),
        )
        .await
        .unwrap();
    assert_eq!(restore.status(), StatusCode::OK);

    // 6. Remove custom plugin and disable/re-enable a default plugin.
    let remove_custom = alice
        .delete("/api/plugins?name=%40e2e%2Fecho")
        .await
        .unwrap();
    assert_eq!(remove_custom.status(), StatusCode::OK);

    let disable_default = alice
        .delete("/api/plugins?name=%40canopy%2Fplugin-todo")
        .await
        .unwrap();
    assert_eq!(disable_default.status(), StatusCode::OK);

    let enable_default = alice
        .post_json(
            "/api/plugins/enable",
            &json!({ "name": "@canopy/plugin-todo" }),
        )
        .await
        .unwrap();
    assert_eq!(enable_default.status(), StatusCode::OK);
}
