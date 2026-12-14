#[cfg(feature = "web")]
use std::pin::pin;

#[cfg(feature = "web")]
use canopy_host_bridge::PluginHostBridge;
#[cfg(feature = "web")]
use canopy_plugin::PluginInstance;
use dioxus::prelude::*;
#[cfg(feature = "web")]
use futures_util::future;

#[cfg(feature = "web")]
use crate::host_bridge::{
    OutboundHostConnection, PluginHostBridgeConnection, WebsocketEventStream, WebsocketUrl,
};
use crate::routes::{
    bootstrap::{RootPluginResponse, client_bootstrap},
    oauth::{get_oauth_consent, submit_oauth_consent},
};

#[derive(Clone, Debug, PartialEq, Routable)]
enum Route {
    #[route("/")]
    Home {},
    #[route("/oauth/consent?:txn")]
    OAuthConsent { txn: String },
}

#[cfg(feature = "web")]
pub fn launch(app: fn() -> Element) {
    dioxus::logger::initialize_default();

    LaunchBuilder::new().launch(app);
}

#[component]
pub fn App() -> Element {
    rsx! { Router::<Route> {} }
}

#[component]
fn Home() -> Element {
    let session_expired = use_signal_sync(|| false);

    let bootstrap = use_server_future(|| async {
        match client_bootstrap().await {
            Ok(bootstrap) => Ok(Some(bootstrap)),
            Err(error) if error.status == dioxus::fullstack::StatusCode::UNAUTHORIZED => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    })?;

    if session_expired() {
        return rsx! { LoginForm { return_path: None } };
    }

    let bootstrap = bootstrap.read();

    match bootstrap.as_ref() {
        Some(Ok(Some(bootstrap))) => {
            let user = &bootstrap.user_profile;
            let tenant = &bootstrap.tenant_info;

            rsx! {
                header {
                    id: "logged-in-user",
                    style: "position:fixed;top:0;left:0;right:0;height:48px;display:flex;align-items:center;gap:12px;padding:0 20px;box-sizing:border-box;background:#f5f6f8;color:#172033;font:14px system-ui;z-index:1;border-bottom:1px solid #ddd;",
                    strong { "Canopy" }
                    span { "Tenant: {tenant.slug}" }
                    span { "Signed in as {user.display_name}" }
                    span { style: "color:#657084;", "({user.email})" }
                }
                if let Some(plugin) = &bootstrap.root_plugin {
                    CanopyHost { root_plugin: plugin.clone(), session_expired }
                } else {
                    main { style: "padding: 68px 20px 20px; font: 16px system-ui;",
                        p { role: "alert",
                            "This tenant isn't configured. Contact your tenant admin."
                        }
                    }
                }
            }
        }
        Some(Ok(None)) => rsx! { LoginForm { return_path: None } },
        Some(Err(error)) => {
            rsx! { div { role: "alert", "Unable to load your session: {error}" } LoginForm { return_path: None } }
        }
        None => rsx! { div { "Loading..." } },
    }
}

fn scope_description(scope: &str) -> &str {
    match scope {
        "mcp:access" => "Access your Canopy workspace and plugins over MCP",
        other => other,
    }
}

#[component]
fn OAuthConsent(txn: String) -> Element {
    let mut submitting = use_signal(|| false);
    let mut denied = use_signal(|| false);
    let mut action_error = use_signal(|| None::<String>);
    let return_path = format!("/oauth/consent?txn={txn}");

    let consent = use_server_future(move || {
        let txn = txn.clone();

        async move {
            match get_oauth_consent(txn).await {
                Ok(details) => Ok(Some(details)),
                Err(error) if error.status == dioxus::fullstack::StatusCode::UNAUTHORIZED => {
                    Ok(None)
                }
                Err(error) => Err(error.to_string()),
            }
        }
    })?;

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
        Some(Ok(None)) => rsx! { LoginForm { return_path: Some(return_path) } },
        Some(Ok(Some(details))) => {
            let approve_txn = details.transaction_id.clone();
            let deny_txn = details.transaction_id.clone();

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
                                    let txn = approve_txn.clone();
                                    async move {
                                        submitting.set(true);
                                        action_error.set(None);
                                        match submit_oauth_consent(txn, true).await {
                                            Ok(response) => {
                                                #[cfg(feature = "web")]
                                                if let Some(redirect_url) = response.redirect_url
                                                    && let Some(window) = web_sys::window()
                                                    && let Err(err) = window.location().set_href(&redirect_url)
                                                {
                                                    action_error.set(Some(format!("Unable to redirect to client: {err:?}")));
                                                }
                                                #[cfg(not(feature = "web"))]
                                                let _ = response;
                                            }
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
                                    let txn = deny_txn.clone();
                                    async move {
                                        submitting.set(true);
                                        action_error.set(None);
                                        match submit_oauth_consent(txn, false).await {
                                            Ok(_) => denied.set(true),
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

#[component]
fn LoginForm(return_path: Option<String>) -> Element {
    let mut tenant_slug = use_signal(|| "acme".to_owned());
    let mut error = use_signal(|| None::<String>);
    let mut submitting = use_signal(|| false);

    rsx! {
        main { style:"min-height:100vh;display:grid;place-items:center;background:#f5f6f8;font-family:system-ui;color:#172033;",
            form { style:"width:320px;padding:32px;background:white;border:1px solid #e0e4eb;border-radius:12px;",
                onsubmit: move |event| {
                    event.prevent_default();
                    let return_path = return_path.clone();
                    async move {
                        submitting.set(true);
                        error.set(None);
                        match crate::routes::auth::login_tenant(tenant_slug(), return_path).await {
                            Ok(login) => {
                                #[cfg(feature="web")]
                                if let Some(window) = web_sys::window()
                                    && let Err(navigation_error) = window.location().set_href(&login.authorization_url)
                                {
                                    error.set(Some(format!("Unable to open identity provider: {navigation_error:?}")));
                                }
                                #[cfg(not(feature="web"))]
                                let _ = login;
                            }
                            Err(login_error) => error.set(Some(login_error.to_string())),
                        }
                        submitting.set(false);
                    }
                },
                h1 { style:"margin-top:0;", "Sign in to Canopy" }
                label { r#for:"tenant-slug", "Tenant" }
                input { id:"tenant-slug", name:"tenant_slug", required:true, value:"{tenant_slug}", autocomplete:"organization", disabled:submitting(),
                    style:"width:100%;box-sizing:border-box;margin:8px 0 20px;padding:10px;border:1px solid #bac3d1;border-radius:6px;font:inherit;",
                    oninput:move |event|tenant_slug.set(event.value()),
                }
                button { r#type:"submit", disabled:submitting(),style:"width:100%;padding:10px;border:0;border-radius:6px;background:#243c64;color:white;font:inherit;cursor:pointer;",
                    if submitting() { "Opening identity provider…" } else { "Sign in" }
                }
                if let Some(message) = error() { p { role:"alert",style:"color:#a02030;", "{message}" } }
            }
        }
    }
}

#[component]
fn CanopyHost(root_plugin: RootPluginResponse, mut session_expired: SyncSignal<bool>) -> Element {
    #[cfg(feature = "web")]
    {
        let mut mounted = use_signal(|| false);

        use_future(move || async move {
            let window = web_sys::window().expect("app must be launched from a valid window");
            let url = WebsocketUrl::try_from(&window).expect("valid event websocket url");
            let bridge = PluginHostBridge::new(OutboundHostConnection::new(session_expired));

            let inbound_connection = PluginHostBridgeConnection::listen(window)
                .expect("failed to initialize plugin host bridge connection");

            mounted.set(true);

            let event_stream = WebsocketEventStream::new(url);
            let rpc = pin!(bridge.serve_connection(inbound_connection));
            let events = pin!(event_stream.run(&bridge));

            future::select(rpc, events).await;

            session_expired.set(true);
        });

        if mounted() {
            return rsx! {
                PluginInstance {
                    instance_id: root_plugin.instance_id,
                    name: root_plugin.name,
                    version: root_plugin.version,
                    id: "canopy-root-plugin",
                    style: "
                        position: fixed;
                        inset: 48px 0 0;
                        width: 100vw;
                        height: calc(100vh - 48px);
                        border: none;
                    ",
                }
            };
        }
    }

    #[cfg(not(feature = "web"))]
    let _ = (root_plugin, session_expired);

    rsx! { div { "Loading..." } }
}
