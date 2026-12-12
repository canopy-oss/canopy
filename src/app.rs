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
use crate::routes::bootstrap::{RootPluginResponse, client_bootstrap};

#[cfg(feature = "web")]
pub fn launch(app: fn() -> Element) {
    dioxus::logger::initialize_default();

    LaunchBuilder::new().launch(app);
}

#[component]
pub fn App() -> Element {
    let session_expired = use_signal_sync(|| false);

    let bootstrap = use_server_future(|| async {
        match client_bootstrap().await {
            Ok(bootstrap) => Ok(Some(bootstrap)),
            Err(error) if error.status == dioxus::fullstack::StatusCode::UNAUTHORIZED => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    })?;

    if session_expired() {
        return rsx! { LoginForm {} };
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
        Some(Ok(None)) => rsx! { LoginForm {} },
        Some(Err(error)) => {
            rsx! { div { role: "alert", "Unable to load your session: {error}" } LoginForm {} }
        }
        None => rsx! { div { "Loading..." } },
    }
}

#[component]
fn LoginForm() -> Element {
    let mut tenant_slug = use_signal(|| "acme".to_owned());
    let mut error = use_signal(|| None::<String>);
    let mut submitting = use_signal(|| false);

    rsx! {
        main { style:"min-height:100vh;display:grid;place-items:center;background:#f5f6f8;font-family:system-ui;color:#172033;",
            form { style:"width:320px;padding:32px;background:white;border:1px solid #e0e4eb;border-radius:12px;",
                onsubmit: move |event| {
                    event.prevent_default();
                    async move {
                        submitting.set(true);
                        error.set(None);
                        match crate::routes::auth::login_tenant(tenant_slug()).await {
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
