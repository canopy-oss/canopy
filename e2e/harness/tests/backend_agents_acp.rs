//! Live backend E2E tests for ACP agents CRUD (HTTP & stdio), chat @mention wakeups,
//! ephemeral MCP token injection, transcript snapshot, SSE streaming, and session cancellation.

use std::time::Duration;

use canopy_e2e::TestStack;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

#[tokio::test]
async fn agents_crud_chat_mention_mcp_probe_transcript_sse_and_cancel() {
    let stack = TestStack::start().await.expect("start e2e stack");
    let alice = stack.login("acme", "alice").await.unwrap();
    let charlie = stack.login("acme", "charlie").await.unwrap();

    // Non-admin cannot create agents.
    let forbidden = charlie
        .post_json(
            "/api/agents",
            &json!({
                "display_name": "Blocked Agent",
                "role": "member",
                "transport": {
                    "type": "acp_http",
                    "endpoint_url": stack.acp_agent.endpoint_url(),
                }
            }),
        )
        .await
        .unwrap();
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

    // 1. Create an HTTP ACP agent backed by the embedded test ACP server.
    let created = alice
        .post_json(
            "/api/agents",
            &json!({
                "display_name": "HTTP Test Agent",
                "description": "Verifies ACP + MCP roundtrip",
                "system_prompt": "Be concise",
                "role": "member",
                "transport": {
                    "type": "acp_http",
                    "endpoint_url": stack.acp_agent.endpoint_url(),
                    "bearer_token": "e2e-outbound-secret",
                    "headers": [{ "name": "X-E2E", "value": "1" }],
                    "mcp_token_ttl_seconds": 300,
                }
            }),
        )
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);

    let agent: Value = created.json().await.unwrap();
    let agent_id: Uuid = agent["id"].as_str().unwrap().parse().unwrap();

    // 2. Also verify creating a stdio ACP agent pointing at `e2e-acp-stdio`.
    let stdio_bin = env!("CARGO_BIN_EXE_e2e-acp-stdio");
    let created_stdio = alice
        .post_json(
            "/api/agents",
            &json!({
                "display_name": "Stdio Test Agent",
                "role": "member",
                "transport": {
                    "type": "acp_stdio",
                    "command": stdio_bin,
                    "args": [],
                    "env": [{ "name": "E2E_AGENT", "value": "1" }],
                }
            }),
        )
        .await
        .unwrap();
    assert_eq!(created_stdio.status(), StatusCode::CREATED);

    let stdio_agent: Value = created_stdio.json().await.unwrap();
    let stdio_agent_id: Uuid = stdio_agent["id"].as_str().unwrap().parse().unwrap();

    // 3. List, Get, Patch agent.
    let listed: Value = alice
        .get("/api/agents")
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(listed["agents"].as_array().unwrap().len() >= 2);

    let got: Value = alice
        .get(&format!("/api/agents/{agent_id}"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(got["display_name"], "HTTP Test Agent");

    let patched: Value = alice
        .patch_json(
            &format!("/api/agents/{agent_id}"),
            &json!({ "display_name": "HTTP Test Agent v2" }),
        )
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(patched["display_name"], "HTTP Test Agent v2");

    // 4. Create a Chat space and @mention the HTTP agent with `mcp-probe` to trigger ACP + MCP callback!
    let root_id = stack.root_plugin_instance_id(&alice).await.unwrap();

    let chat_space: Value = alice
        .invoke_rpc(
            root_id,
            "create",
            json!({ "name": "Agent Room", "plugin_name": "@canopy/plugin-chat" }),
            None,
        )
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let chat_id: Uuid = chat_space["data"]["plugin"]["instance_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    let send_resp = alice
        .invoke_rpc(
            chat_id,
            "send_message",
            json!({
                "message": { "type": "text", "body": "Hello @agent please run mcp-probe" },
                "mention_ids": [agent_id],
            }),
            None,
        )
        .await
        .unwrap();
    assert_eq!(send_resp.status(), StatusCode::OK);

    // 5. Wait for background worker to create ACP session and deliver prompt.
    let session_id = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let sessions_resp: Value = alice
                .get(&format!("/api/agents/{agent_id}/sessions"))
                .await
                .unwrap()
                .json()
                .await
                .unwrap();

            if let Some(first) = sessions_resp["sessions"].as_array().and_then(|s| s.first())
                && first["status"] == "ready"
            {
                break first["id"].as_str().unwrap().to_owned();
            }

            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("timed out waiting for ACP session to become ready");

    // 6. Poll transcript until agent reply containing `mcp=ok` is present.
    let transcript_json = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let resp = alice
                .get(&format!("/api/agents/sessions/{session_id}/transcript"))
                .await
                .unwrap();

            if resp.status() == StatusCode::OK {
                let body: Value = resp.json().await.unwrap();
                let serialized = body.to_string();

                if serialized.contains("e2e-agent-reply:") {
                    break body;
                }
            }

            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("timed out waiting for ACP transcript reply");

    let transcript_str = transcript_json.to_string();
    assert!(
        transcript_str.contains("mcp=ok tools_present=true"),
        "expected agent to authenticate to Canopy /mcp with ephemeral token, got: {transcript_str}",
    );

    // 7. Connect to SSE transcript stream and verify replay event + replay_complete arrive.
    let sse_resp = alice
        .get(&format!(
            "/api/agents/sessions/{session_id}/transcript/stream"
        ))
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), StatusCode::OK);

    let mut sse_stream = sse_resp.bytes_stream();
    let mut collected = String::new();

    tokio::time::timeout(Duration::from_secs(10), async {
        use futures::StreamExt;

        while let Some(Ok(chunk)) = sse_stream.next().await {
            collected.push_str(&String::from_utf8_lossy(&chunk));

            if collected.contains("replay_complete") {
                break;
            }
        }
    })
    .await
    .expect("timed out waiting for SSE replay_complete");

    assert!(collected.contains("e2e-agent-reply:"));
    assert!(collected.contains("replay_complete"));

    // 8. Cancel the session via POST /api/agents/sessions/{session_id}/cancel.
    let cancel_resp = alice
        .post_empty(&format!("/api/agents/sessions/{session_id}/cancel"))
        .await
        .unwrap();
    assert_eq!(cancel_resp.status(), StatusCode::NO_CONTENT);
    assert!(stack.acp_agent.any_cancelled());

    // 9. Delete both agents.
    assert_eq!(
        alice
            .delete(&format!("/api/agents/{agent_id}"))
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT,
    );
    assert_eq!(
        alice
            .delete(&format!("/api/agents/{stdio_agent_id}"))
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT,
    );
}
