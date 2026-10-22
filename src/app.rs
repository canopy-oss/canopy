use dioxus::prelude::*;

use crate::routes::runtime::RootPluginResponse;

/// Fetch the root plugin through the shared fullstack route.
#[component]
pub fn App() -> Element {
    let root_plugin = use_server_future(|| async {
        crate::routes::runtime::root()
            .await
            .map_err(|error| error.to_string())
    })?;

    rsx! { CanopyHost { root_plugin: root_plugin.read().clone() } }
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
                    inset: 0;
                    width: 100vw;
                    height: 100vh;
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
