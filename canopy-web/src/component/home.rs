use canopy_api_client::Error;
use dioxus::prelude::*;

use crate::component::{login::LoginForm, plugin_host::CanopyHost};

#[component]
pub fn Home() -> Element {
    let session_expired = use_signal_sync(|| false);

    let client = use_context::<canopy_api_client::Client>();
    let bootstrap_client = client.clone();
    let bootstrap = use_resource(move || {
        let client = bootstrap_client.clone();

        async move { client.client_bootstrap().await }
    });

    if session_expired() {
        return rsx! { LoginForm { return_path: None } };
    }

    match bootstrap.read().as_ref() {
        Some(Ok(session)) => {
            let user = &session.user_profile;
            let tenant = &session.tenant_info;

            rsx! {
                header {
                    id: "logged-in-user",
                    style: "position:fixed;top:0;left:0;right:0;height:48px;display:flex;align-items:center;gap:12px;padding:0 20px;box-sizing:border-box;background:#f5f6f8;color:#172033;font:14px system-ui;z-index:1;border-bottom:1px solid #ddd;",
                    strong { "Canopy" }
                    span { "Tenant: {tenant.slug}" }
                    span { "Signed in as {user.display_name}" }
                    if let Some(email) = &user.email {
                        span { style: "color:#657084;", "({email})" }
                    }
                }
                CanopyHost {
                    root_plugin: session.root_plugin.clone(),
                    session_expired,
                }
            }
        }
        Some(Err(Error::ErrorResponse(response))) if response.status() == 409 => rsx! {
            main { style: "padding: 20px; font: 16px system-ui;",
                p { role: "alert",
                    "This tenant isn't configured. Contact your tenant admin."
                }
            }
        },
        Some(Err(Error::ErrorResponse(response))) if response.status() == 401 => {
            rsx! { LoginForm { return_path: None } }
        }
        Some(Err(error)) => {
            rsx! { div { role: "alert", "Unable to load your session: {error}" } LoginForm { return_path: None } }
        }
        None => rsx! { div { "Loading..." } },
    }
}
