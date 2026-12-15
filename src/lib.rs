#[cfg(feature = "web")]
mod api;
#[cfg(feature = "web")]
mod app;
#[cfg(feature = "web")]
pub use app::App;
#[cfg(feature = "web")]
pub use app::launch;

#[cfg(feature = "web")]
mod host_bridge;
#[cfg(feature = "web")]
pub use host_bridge::{InboundBridgeError, OutboundHostConnection, PluginHostBridgeConnection};

#[cfg(feature = "server")]
mod config;
#[cfg(feature = "server")]
pub mod routes;
#[cfg(feature = "server")]
mod state;

#[cfg(feature = "server")]
pub async fn router() -> anyhow::Result<axum::Router> {
    let path = std::env::var_os("CANOPY_CONFIG")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "canopy.toml".into());

    let state = state::AppState::new(&config::Config::load(&path)?).await?;

    let public = std::env::var_os("CANOPY_PUBLIC_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "target/dx/canopy/debug/web/public".into());

    Ok(with_routes(frontend(public), state))
}

#[cfg(feature = "server")]
fn frontend(public: std::path::PathBuf) -> axum::Router {
    use tower_http::services::{ServeDir, ServeFile};

    axum::Router::new()
        .route_service("/oauth/consent", ServeFile::new(public.join("index.html")))
        .fallback_service(ServeDir::new(public))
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
        .merge(routes::auth::router(origins.clone()))
        .merge(routes::bootstrap::router())
        .merge(routes::user::router())
        .merge(routes::oauth::consent_router(origins.clone()))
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
