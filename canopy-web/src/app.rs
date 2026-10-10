use dioxus::prelude::*;

/// The fields the host needs to render a plugin frame.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginView {
    pub name: String,
    pub version: String,
    pub entrypoint: String,
}

#[component]
pub fn CanopyHost(root_plugin: Option<Result<PluginView, String>>) -> Element {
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
