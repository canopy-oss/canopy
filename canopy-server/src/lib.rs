mod acp_dispatcher;
mod config;
pub mod openapi;
pub mod routes;
mod state;

pub async fn router() -> anyhow::Result<axum::Router> {
    let path = std::env::var_os("CANOPY_SERVER_CONFIG")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            let local = std::path::PathBuf::from("canopy.toml");

            if local.exists() {
                return local;
            }

            dirs::config_dir()
                .map(|dir| dir.join("canopy/server/config.toml"))
                .unwrap_or(local)
        });

    let state = state::AppState::new(&config::Config::load(&path)?).await?;

    let public = std::env::var_os("CANOPY_SERVER_PUBLIC_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "target/dx/canopy-web/debug/web/public".into());

    Ok(with_routes(frontend(public), state))
}

fn frontend(public: std::path::PathBuf) -> axum::Router {
    use tower_http::services::{ServeDir, ServeFile};

    axum::Router::new()
        .route_service("/oauth/consent", ServeFile::new(public.join("index.html")))
        .fallback_service(ServeDir::new(public))
}

fn with_routes(router: axum::Router, state: state::AppState) -> axum::Router {
    use axum::http::{HeaderValue, header};
    use tower_http::set_header::SetResponseHeaderLayer;

    let origins = routes::extractors::origin::RequestOrigins::new(state.public_origin.clone());

    let api = routes::api().with_state(routes::ApiState {
        origins: origins.clone(),
        tenants: state.tenants,
        users: state.users,
        health: state.health_check,
        rpc: state.rpc.clone(),
        acp: state.acp.clone(),
    });

    router
        .layer(SetResponseHeaderLayer::appending(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("frame-ancestors 'none'"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("DENY"),
        ))
        .merge(axum::Router::from(api))
        .merge(routes::plugin::router(state.plugins))
        .merge(routes::events::router(state.events, origins))
        .merge(routes::agents::stream_router(state.acp.clone()))
        .merge(routes::oauth::router(
            state.oauth_server,
            state.oauth_consent.clone(),
        ))
        .merge(canopy_mcp_server::axum::router(
            state.bearer_auth.clone(),
            state.bootstrap.clone(),
            state.rpc,
            state.acp,
            state.public_origin.clone(),
        ))
        .layer(axum::Extension(routes::extractors::origin::RequestOrigins::new(state.public_origin.clone())))
        .layer(axum::Extension(state.auth_cookies))
        .layer(axum::Extension(state.auth))
        .layer(axum::Extension(state.oauth_consent))
        .route("/.well-known/oauth-protected-resource/api",axum::routing::get(routes::oauth::api_metadata))
        .layer(axum::Extension(state.oauth_resource))
        .layer(axum::Extension(state.bearer_auth))
        .layer(axum::Extension(state.sessions))
        .layer(axum::Extension(state.bootstrap))
        .layer(tower_http::trace::TraceLayer::new_for_http().make_span_with(
            |request: &axum::http::Request<_>| {
                // Callback query strings contain authorization codes and state.
                tracing::info_span!("request", method = %request.method(), path = request.uri().path())
            },
        ))
}
