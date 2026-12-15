mod app;
pub use app::App;
#[cfg(feature = "web")]
pub use app::launch;

#[cfg(feature = "web")]
mod host_bridge;
#[cfg(feature = "web")]
pub use host_bridge::{InboundBridgeError, OutboundHostConnection, PluginHostBridgeConnection};

#[cfg(feature = "server")]
mod config;
pub mod routes;
#[cfg(feature = "server")]
mod state;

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
    use axum::http::{HeaderValue, header};
    use tower_http::set_header::SetResponseHeaderLayer;

    let origins = routes::extractors::origin::RequestOrigins::new(state.public_origin.clone());

    router
        .layer(SetResponseHeaderLayer::appending(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("frame-ancestors 'none'"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("DENY"),
        ))
        .merge(routes::tenant::router(state.tenants))
        .merge(routes::plugin::router(state.plugins))
        .merge(routes::events::router(state.events, origins.clone()))
        .merge(routes::health::router(state.health_check))
        .merge(routes::oauth::router(
            state.oauth_server,
            state.oauth_consent.clone(),
        ))
        .merge(canopy_mcp_server::axum::router(
            state.oauth_resource.clone(),
            state.bootstrap.clone(),
            state.rpc.clone(),
            state.public_origin.clone(),
        ))
        .merge(routes::rpc::router(state.rpc))
        .layer(axum::Extension(state.auth_cookies))
        .layer(axum::Extension(state.auth))
        .layer(axum::Extension(state.oauth_consent))
        .layer(axum::Extension(state.sessions))
        .layer(axum::Extension(state.users))
        .layer(axum::Extension(state.bootstrap))
        .layer(tower_http::trace::TraceLayer::new_for_http().make_span_with(
            |request: &axum::http::Request<_>| {
                // Callback query strings contain authorization codes and state.
                tracing::info_span!("request", method = %request.method(), path = request.uri().path())
            },
        ))
}
