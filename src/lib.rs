use dioxus::prelude::*;

#[cfg(feature = "server")]
mod config;
pub mod routes;
#[cfg(feature = "server")]
mod state;

/// Connect the shared fullstack route to the host component.
#[component]
pub fn App() -> Element {
    let root_plugin = use_server_future(|| async {
        routes::runtime::root()
            .await
            .map_err(|error| error.to_string())
    })?;
    rsx! { canopy_web::CanopyHost { root_plugin: root_plugin.read().clone().map(|result| result.map(Into::into)) } }
}

impl From<routes::runtime::RootPluginResponse> for canopy_web::PluginView {
    fn from(plugin: routes::runtime::RootPluginResponse) -> Self {
        Self {
            name: plugin.name,
            version: plugin.version,
            entrypoint: plugin.entrypoint,
        }
    }
}

/// Initialize resources once, then compose Dioxus and custom Axum routes.
#[cfg(feature = "server")]
pub async fn router() -> anyhow::Result<axum::Router> {
    use std::path::PathBuf;
    use tokio::sync::OnceCell;
    // Router rebuilds reuse the cache lock and database connection.
    static STATE: OnceCell<state::AppState> = OnceCell::const_new();
    let state = STATE
        .get_or_try_init(|| async {
            let path = std::env::var_os("CANOPY_CONFIG")
                .map(PathBuf::from)
                .unwrap_or_else(|| "canopy.toml".into());
            state::AppState::new(&config::Config::load(&path)?).await
        })
        .await?;
    Ok(with_routes(dioxus::server::router(App), state.clone()))
}

#[cfg(feature = "server")]
fn with_routes(router: axum::Router, state: state::AppState) -> axum::Router {
    router
        .merge(routes::plugin::router(state.plugins))
        .merge(routes::runtime::router())
        .layer(axum::Extension(state.runtime))
        .layer(tower_http::trace::TraceLayer::new_for_http())
}

#[cfg(all(test, feature = "server"))]
mod tests;
