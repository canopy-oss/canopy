//! Meta-test ensuring every HTTP operation in `openapi.json` is explicitly accounted for in the E2E suite.

use std::collections::BTreeSet;

use canopy_e2e::workspace_root;
use serde_json::Value;

const COVERED_OPENAPI_OPERATIONS: &[(&str, &str)] = &[
    // backend_auth.rs
    ("GET", "/api/health"),
    ("POST", "/api/auth/login"),
    ("POST", "/api/auth/logout"),
    ("POST", "/api/auth/logout-everywhere"),
    // backend_users_groups.rs
    ("GET", "/api/user/me"),
    ("GET", "/api/user/me/tokens"),
    ("POST", "/api/user/me/tokens"),
    ("DELETE", "/api/user/me/tokens/{id}"),
    ("GET", "/api/users/{id}"),
    ("GET", "/api/users/{id}/photo"),
    ("POST", "/api/users/batch"),
    ("GET", "/api/groups"),
    ("POST", "/api/groups"),
    ("GET", "/api/groups/{id}"),
    ("PUT", "/api/groups/{id}"),
    ("DELETE", "/api/groups/{id}"),
    // backend_service_accounts.rs
    ("GET", "/api/service-accounts"),
    ("POST", "/api/service-accounts"),
    ("GET", "/api/service-accounts/{id}"),
    ("PATCH", "/api/service-accounts/{id}"),
    ("DELETE", "/api/service-accounts/{id}"),
    ("GET", "/api/service-accounts/{id}/tokens"),
    ("POST", "/api/service-accounts/{id}/tokens"),
    ("DELETE", "/api/service-accounts/{id}/tokens/{token_id}"),
    ("GET", "/api/service-accounts/{id}/webhooks"),
    ("POST", "/api/service-accounts/{id}/webhooks"),
    ("DELETE", "/api/service-accounts/{id}/webhooks/{webhook_id}"),
    // backend_plugins_rpc.rs
    ("GET", "/api/client/bootstrap"),
    ("GET", "/api/plugins"),
    ("POST", "/api/plugins"),
    ("DELETE", "/api/plugins"),
    ("POST", "/api/plugins/enable"),
    ("PUT", "/api/tenant/root-plugin"),
    ("GET", "/api/rpc/{instance_id}"),
    ("POST", "/api/rpc/{instance_id}"),
    ("GET", "/api/rpc/{instance_id}/users"),
    // backend_realtime.rs
    ("GET", "/api/live/{id}"),
    // backend_oauth_mcp.rs
    ("GET", "/api/oauth/consent"),
    ("POST", "/api/oauth/consent/login"),
    ("POST", "/api/oauth/consent/decision"),
    ("GET", "/api/oauth/grants"),
    ("DELETE", "/api/oauth/grants/{id}"),
    // backend_agents_acp.rs
    ("GET", "/api/agents"),
    ("POST", "/api/agents"),
    ("GET", "/api/agents/{id}"),
    ("PATCH", "/api/agents/{id}"),
    ("DELETE", "/api/agents/{id}"),
    ("GET", "/api/agents/{id}/sessions"),
    ("GET", "/api/agents/sessions/{session_id}/transcript"),
    ("POST", "/api/agents/sessions/{session_id}/cancel"),
];

#[test]
fn every_openapi_operation_is_covered_by_e2e_suite() {
    let spec_path = workspace_root().join("openapi.json");
    let raw = std::fs::read_to_string(&spec_path).expect("read openapi.json");
    let spec: Value = serde_json::from_str(&raw).expect("parse openapi.json");

    let mut spec_ops = BTreeSet::new();

    for (path, methods) in spec["paths"].as_object().expect("paths object") {
        for method in methods.as_object().expect("methods object").keys() {
            let upper = method.to_ascii_uppercase();

            if matches!(upper.as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE") {
                spec_ops.insert((upper, path.clone()));
            }
        }
    }

    let covered: BTreeSet<(String, String)> = COVERED_OPENAPI_OPERATIONS
        .iter()
        .map(|(m, p)| ((*m).to_owned(), (*p).to_owned()))
        .collect();

    let missing: Vec<_> = spec_ops.difference(&covered).collect();
    let stale: Vec<_> = covered.difference(&spec_ops).collect();

    assert!(
        missing.is_empty(),
        "OpenAPI endpoints missing from E2E suite: {missing:#?}",
    );

    assert!(
        stale.is_empty(),
        "E2E coverage registry lists stale endpoints not in openapi.json: {stale:#?}",
    );
}
