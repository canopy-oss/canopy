use dioxus::prelude::*;

pub mod rpc;

#[derive(Clone, Copy)]
struct PluginApp(fn() -> Element);

/// Launch a plugin after connecting its RPC client to the Canopy host.
///
/// Components can access the connected client with
/// `use_context::<SharedRpcClient>()`.
pub fn launch(app: fn() -> Element) {
    LaunchBuilder::new()
        .with_context(PluginApp(app))
        .launch(PluginRoot);
}

#[component]
fn PluginRoot() -> Element {
    rsx! {
        SuspenseBoundary {
            fallback: |_| rsx! { p { "Loading..." } },
            RpcProvider {}
        }
    }
}

#[component]
fn RpcProvider() -> Element {
    #[allow(non_snake_case)]
    let App = use_context::<PluginApp>().0;
    let client = use_resource(initialize_rpc_client).suspend()?;
    let client = match &*client.read() {
        Ok(client) => client.clone(),
        Err(err) => return rsx! { p { "Failed to connect: {err}" } },
    };

    // This is not a hook: publish the required client only after initialization.
    provide_context(client);
    rsx! { App {} }
}
