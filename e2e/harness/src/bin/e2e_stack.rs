//! Launches an ephemeral full Canopy E2E stack (for Playwright or external scripts) and emits connection JSON.

#![recursion_limit = "256"]

use std::io::Write;

use anyhow::Result;
use canopy_e2e::{MatrixProfile, TestStack, TestStackOptions, ZeroconfStack};
use serde_json::json;

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = args
        .iter()
        .position(|a| a == "--mode")
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
        .unwrap_or("full");

    if mode == "zeroconf" {
        let stack = ZeroconfStack::start(true).await?;

        let info = json!({
            "mode": "zeroconf",
            "serverUrl": stack.base_url,
            "passkeySetupUrl": stack.setup_url,
        });

        println!("{info}");
        std::io::stdout().flush()?;

        wait_for_shutdown().await;
        drop(stack);

        return Ok(());
    }

    let profile = args
        .iter()
        .position(|a| a == "--profile")
        .and_then(|i| args.get(i + 1))
        .map(|s| match s.as_str() {
            "distributed" => MatrixProfile::Distributed,
            _ => MatrixProfile::Local,
        })
        .unwrap_or_else(MatrixProfile::from_env);

    let stack = TestStack::start_with_options(TestStackOptions {
        profile,
        interactive_idp: true,
        load_default_plugins: true,
        allow_stdio_agents: true,
    })
    .await?;

    // Mint an admin token and register the embedded ACP HTTP agent in `acme` for browser chat tests.
    let (_, admin_token) = stack
        .mint_admin_token(
            "acme",
            &["api:read", "api:write", "api:admin:read", "api:admin:write"],
        )
        .await?;

    let admin_client = stack.client().with_bearer(&admin_token);
    let agent_resp = admin_client
        .post_json(
            "/api/agents",
            &json!({
                "display_name": "E2E Assistant",
                "description": "Embedded ACP test agent",
                "role": "member",
                "transport": {
                    "type": "acp_http",
                    "endpoint_url": stack.acp_agent.endpoint_url(),
                }
            }),
        )
        .await?;

    let agent_json: serde_json::Value = agent_resp.json().await?;
    let passkey_setup_url = stack.issue_passkey_setup_link().await?;
    let root_instance_id = stack.root_plugin_instance_id(&admin_client).await?;

    let info = json!({
        "mode": "full",
        "profile": stack.profile.as_str(),
        "serverUrl": stack.primary_url,
        "secondaryServerUrl": stack.secondary_url,
        "oidcIssuerUrl": stack.idp.issuer_url(),
        "acpEndpointUrl": stack.acp_agent.endpoint_url(),
        "agentId": agent_json["id"],
        "agentName": "E2E Assistant",
        "adminToken": admin_token,
        "rootInstanceId": root_instance_id,
        "passkeySetupUrl": passkey_setup_url,
    });

    println!("{info}");
    std::io::stdout().flush()?;

    wait_for_shutdown().await;
    drop(stack);

    Ok(())
}

async fn wait_for_shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let term = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let term = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = term => {}
    }
}
