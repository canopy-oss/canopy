use canopy_api_client::{Error, types::ConsentDecision};
use canopy_protocol::{ApiScope, McpScope, Scope};
use dioxus::prelude::*;
use uuid::Uuid;

use crate::component::login::LoginForm;

fn scope_description(scope: &str) -> &str {
    match scope.parse::<Scope>() {
        Ok(Scope::Api(ApiScope::Read)) => "Read your Canopy data",
        Ok(Scope::Api(ApiScope::Write)) => "Make changes on your behalf in Canopy",
        Ok(Scope::Api(ApiScope::AdminRead)) => "Read tenant administration settings",
        Ok(Scope::Api(ApiScope::AdminWrite)) => "Manage tenant administration settings",
        Ok(Scope::Mcp(McpScope::Access)) => "Access your Canopy workspace and plugins over MCP",
        Err(_) => scope,
    }
}

#[component]
pub fn OAuthConsent(txn: String) -> Element {
    let client = use_context::<canopy_api_client::Client>();
    let mut submitting = use_signal(|| false);
    let mut denied = use_signal(|| false);
    let mut action_error = use_signal(|| None::<String>);
    let return_path = format!("/oauth/consent?txn={txn}");

    let consent_client = client.clone();
    let consent = use_resource(move || {
        let client = consent_client.clone();
        let txn = txn.clone();

        async move {
            let txn_id = txn
                .parse::<Uuid>()
                .map_err(|_| Error::InvalidRequest("Invalid authorization request".to_owned()))?;

            client.get_oauth_consent(&txn_id).await
        }
    });

    if denied() {
        return rsx! {
            main { style: "min-height:100vh;display:grid;place-items:center;background:#f5f6f8;font-family:system-ui;color:#172033;padding:24px;box-sizing:border-box;",
                section { style: "width:420px;max-width:100%;padding:32px;background:white;border:1px solid #e0e4eb;border-radius:12px;",
                    h1 { style: "margin-top:0;font-size:20px;", "Authorization denied" }
                    p { style: "margin:8px 0 0;color:#4a5568;line-height:1.5;",
                        "No access was granted. You may close this window."
                    }
                }
            }
        };
    }

    let consent_state = consent.read();

    match consent_state.as_ref() {
        Some(Err(Error::ErrorResponse(response))) if response.status() == 401 => {
            rsx! { LoginForm { return_path: Some(return_path) } }
        }
        Some(Ok(response)) => {
            let details = response.as_ref();
            let txn = details.transaction_id;
            let client_for_approval = client.clone();
            let client_for_denial = client.clone();

            rsx! {
                main { style: "min-height:100vh;display:grid;place-items:center;background:#f5f6f8;font-family:system-ui;color:#172033;padding:24px;box-sizing:border-box;",
                    section { style: "width:440px;max-width:100%;padding:32px;background:white;border:1px solid #e0e4eb;border-radius:12px;",
                        h1 { style: "margin-top:0;font-size:22px;", "Authorize application" }
                        p { style: "margin:8px 0 16px;line-height:1.5;",
                            strong { "{details.client_name}" }
                            " ("
                            code { "{details.client_host}" }
                            ") wants to access your Canopy workspace "
                            strong { "{details.tenant_slug}" }
                            "."
                        }
                        div { style: "padding:12px 14px;background:#f5f6f8;border-radius:8px;margin-bottom:16px;font-size:14px;line-height:1.5;",
                            div { "Signed in as {details.user_display_name} ({details.user_email})" }
                            div { style: "color:#657084;margin-top:4px;", "Resource: {details.resource}" }
                            div { style: "color:#657084;margin-top:4px;",
                                "Redirect destination: "
                                code { "{details.redirect_host}" }
                            }
                        }
                        if details.redirect_is_loopback {
                            p { style: "padding:10px 12px;background:#fff8e6;border:1px solid #f0d58c;border-radius:8px;font-size:13px;color:#6b4f00;margin:0 0 16px;line-height:1.4;",
                                "This application redirects to a local program running on your computer ({details.redirect_host}). Only approve if you started this sign-in locally."
                            }
                        }
                        if !details.scopes.is_empty() {
                            div { style: "margin-bottom:16px;",
                                div { style: "font-size:13px;font-weight:600;color:#4a5568;margin-bottom:6px;", "Requested permissions" }
                                ul { style: "margin:0;padding-left:18px;font-size:14px;line-height:1.5;",
                                    for scope in &details.scopes {
                                        li { "{scope_description(scope)} ({scope})" }
                                    }
                                }
                            }
                        }
                        p { style: "font-size:13px;color:#4a5568;margin:0 0 20px;line-height:1.4;",
                            "Approving grants persistent access via refresh tokens until you revoke this application."
                        }
                        div { style: "display:flex;gap:12px;",
                            button {
                                r#type: "button",
                                disabled: submitting(),
                                style: "flex:1;padding:10px;border:0;border-radius:6px;background:#243c64;color:white;font:inherit;cursor:pointer;",
                                onclick: move |_| {
                                    let client = client_for_approval.clone();

                                    async move {
                                        submitting.set(true);
                                        action_error.set(None);
                                        match client.submit_oauth_consent(&ConsentDecision { txn, approved: true }).await {
                                            Ok(response) => {
                                                if let Some(redirect_url) = response.redirect_url.as_deref()
                                                    && let Some(window) = web_sys::window()
                                                    && let Err(err) = window.location().set_href(redirect_url)
                                                {
                                                    action_error.set(Some(format!("Unable to redirect to client: {err:?}")));
                                                }
                                            }
                                            Err(Error::ErrorResponse(response)) => action_error.set(Some(response.message.clone())),
                                            Err(err) => action_error.set(Some(err.to_string())),
                                        }
                                        submitting.set(false);
                                    }
                                },
                                if submitting() { "Authorizing…" } else { "Approve" }
                            }
                            button {
                                r#type: "button",
                                disabled: submitting(),
                                style: "flex:1;padding:10px;border:1px solid #bac3d1;border-radius:6px;background:white;color:#172033;font:inherit;cursor:pointer;",
                                onclick: move |_| {
                                    let client = client_for_denial.clone();

                                    async move {
                                        submitting.set(true);
                                        action_error.set(None);
                                        match client.submit_oauth_consent(&ConsentDecision { txn, approved: false }).await {
                                            Ok(response) => {
                                                denied.set(true);

                                                if let Some(url) = response.redirect_url.as_deref()
                                                    && let Some(window) = web_sys::window()
                                                {
                                                    let _ = window.location().set_href(url);
                                                }
                                            }
                                            Err(Error::ErrorResponse(response)) => action_error.set(Some(response.message.clone())),
                                            Err(err) => action_error.set(Some(err.to_string())),
                                        }
                                        submitting.set(false);
                                    }
                                },
                                "Deny"
                            }
                        }
                        if let Some(message) = action_error() {
                            p { role: "alert", style: "color:#a02030;margin-top:12px;", "{message}" }
                        }
                    }
                }
            }
        }
        Some(Err(error)) => rsx! {
            main { style: "min-height:100vh;display:grid;place-items:center;background:#f5f6f8;font-family:system-ui;color:#172033;",
                div { style: "width:380px;padding:32px;background:white;border:1px solid #e0e4eb;border-radius:12px;",
                    h1 { style: "margin-top:0;font-size:20px;", "Authorization unavailable" }
                    p { role: "alert", style: "color:#a02030;", "{error}" }
                }
            }
        },
        None => rsx! { div { "Loading..." } },
    }
}
