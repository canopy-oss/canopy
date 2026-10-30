use dioxus::prelude::*;

use crate::routes::runtime::RootPluginResponse;

/// Fetch the root plugin through the shared fullstack route.
#[component]
pub fn App() -> Element {
    let current_user = use_server_future(|| async {
        match crate::routes::user::me().await {
            Ok(user) => Ok(Some(user)),
            Err(error) if error.status == dioxus::fullstack::StatusCode::UNAUTHORIZED => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    })?;
    let root_plugin = use_server_future(|| async {
        crate::routes::runtime::root()
            .await
            .map_err(|error| error.to_string())
    })?;

    match current_user.read().clone() {
        Some(Ok(Some(user))) => rsx! {
            div {
                id: "logged-in-user",
                style: "position:fixed;top:0;left:0;right:0;height:48px;display:flex;align-items:center;gap:12px;padding:0 20px;box-sizing:border-box;background:#f5f6f8;color:#172033;font:14px system-ui;z-index:1;border-bottom:1px solid #ddd;",
                strong { "Canopy" }
                span { "Signed in as {user.display_name}" }
                span { style:"color:#657084;", "({user.email})" }
            }
            CanopyHost { root_plugin: root_plugin.read().clone() }
        },
        Some(Ok(None)) => rsx! { LoginForm {} },
        Some(Err(error)) => {
            rsx! { div { role:"alert", "Unable to load your session: {error}" } LoginForm {} }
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
fn CanopyHost(root_plugin: Option<Result<RootPluginResponse, String>>) -> Element {
    // Wait for hydration so bootstrap has installed the host message listener
    // before the iframe can announce that its plugin is ready.
    let mut mounted = use_signal(|| false);

    use_effect(move || mounted.set(true));

    if !mounted() {
        return rsx! { div { "Loading..." } };
    }

    match root_plugin {
        Some(Ok(plugin)) => rsx! {
            iframe {
                id: "canopy-root-plugin",
                src: "{plugin.entrypoint}",
                title: "{plugin.name} {plugin.version}",
                referrerpolicy: "no-referrer",
                "sandbox": "allow-scripts",
                style: "
                    position: fixed;
                    inset: 48px 0 0;
                    width: 100vw;
                    height: calc(100vh - 48px);
                    border: none;
                 ",
            }
        },
        Some(Err(err)) => rsx! {
            div { "Failed to load root plugin: {err}" }
        },
        None => rsx! {
            div { "Loading..." }
        },
    }
}
