mod config;
pub mod openapi;
pub mod routes;
mod state;
#[cfg(feature = "web")]
mod web;

pub use config::Config;

pub async fn router() -> anyhow::Result<axum::Router> {
    let config = Config::load()?;

    router_with_config(&config).await
}

pub async fn router_with_config(config: &Config) -> anyhow::Result<axum::Router> {
    let state = state::AppState::new(config).await?;

    Ok(with_routes(frontend(), state))
}

#[cfg(feature = "web")]
fn frontend() -> axum::Router {
    match std::env::var_os("CANOPY_NSH_WEB_DIR") {
        Some(dir) => web::router(std::path::PathBuf::from(dir)),
        None => web::embedded_router(),
    }
}

#[cfg(not(feature = "web"))]
fn frontend() -> axum::Router {
    axum::Router::new()
}

fn with_routes(router: axum::Router, state: state::AppState) -> axum::Router {
    let origins = routes::extractors::origin::RequestOrigins::new(state.public_origin.clone());

    let api_state = routes::ApiState {
        origins: origins.clone(),
        tenants: state.tenants,
        users: state.users.clone(),
        health: state.health_check,
        rpc: state.rpc.clone(),
        webhooks: state.webhooks.clone(),
        acp: state.acp.clone(),
        live: state.live.clone(),
    };

    let api: axum::Router = routes::api().with_state(api_state).into();
    let events = routes::events::router(state.events, origins.clone());
    let live = routes::live::router(state.live, origins);
    let agent_streams = routes::agents::stream_router(state.acp.clone());

    let attach_extensions = |r: axum::Router| {
        r.layer(axum::Extension(
            routes::extractors::origin::RequestOrigins::new(state.public_origin.clone()),
        ))
        .layer(axum::Extension(state.auth_cookies))
        .layer(axum::Extension(state.auth.clone()))
        .layer(axum::Extension(state.oauth_consent.clone()))
        .layer(axum::Extension(state.oauth_resource.clone()))
        .layer(axum::Extension(state.bearer_auth.clone()))
        .layer(axum::Extension(state.sessions.clone()))
        .layer(axum::Extension(state.bootstrap.clone()))
    };

    let tenant_scoped = attach_extensions(
        api.clone()
            .merge(events.clone())
            .merge(live.clone())
            .merge(agent_streams.clone()),
    );

    attach_extensions(
        router
            .merge(api)
            .nest_service(
                "/t/{tenant}",
                tower::service_fn(move |mut request: axum::extract::Request| {
                    let mut inner = tenant_scoped.clone();

                    async move {
                        let tenant = extract_scoped_tenant(&mut request);

                        // Clear outer `UrlParams` so inner `Path<T>` extractors only see inner
                        // params, while preserving `hyper::upgrade::OnUpgrade` for WebSockets.
                        let on_upgrade = request
                            .extensions_mut()
                            .remove::<hyper::upgrade::OnUpgrade>();

                        request.extensions_mut().clear();

                        if let Some(on_upgrade) = on_upgrade {
                            request.extensions_mut().insert(on_upgrade);
                        }

                        if let Some(tenant) = tenant {
                            request
                                .extensions_mut()
                                .insert(routes::extractors::session::ScopedTenantSlug(tenant));
                        }

                        tower::ServiceExt::oneshot(&mut inner, request).await
                    }
                }),
            )
            .merge(routes::webhooks::trigger_router(state.webhooks))
            .merge(routes::plugin::router(
                state.plugins,
                state.disable_plugin_asset_cache,
            ))
            .merge(events)
            .merge(live)
            .merge(agent_streams)
            .merge(routes::oauth::router(
                state.oauth_server,
                state.oauth_consent.clone(),
            ))
            .merge(canopy_mcp_server::axum::router(
                state.bearer_auth.clone(),
                state.bootstrap.clone(),
                state.rpc,
                state.acp,
                state.users.clone(),
                state.public_origin.clone(),
            ))
            .route(
                "/.well-known/oauth-protected-resource/api",
                axum::routing::get(routes::oauth::api_metadata),
            ),
    )
    .layer(
        tower_http::trace::TraceLayer::new_for_http().make_span_with(
            |request: &axum::http::Request<_>| {
                // Callback query strings and webhook paths contain secrets.
                tracing::info_span!(
                    "request",
                    method = %request.method(),
                    path = redacted_trace_path(request.uri().path()),
                )
            },
        ),
    )
}

fn redacted_trace_path(path: &str) -> &str {
    if path.starts_with("/webhooks/") {
        "/webhooks/[redacted]"
    } else {
        path
    }
}

fn extract_scoped_tenant(request: &mut axum::extract::Request) -> Option<String> {
    let matched = request
        .extensions()
        .get::<axum::extract::OriginalUri>()
        .map(|uri| uri.0.path().to_owned())
        .unwrap_or_else(|| request.uri().path().to_owned());

    let rest = matched.strip_prefix("/t/")?;
    let (tenant, _) = rest.split_once('/').unwrap_or((rest, ""));

    (!tenant.is_empty()).then(|| tenant.to_owned())
}

#[cfg(test)]
mod tests {
    use super::redacted_trace_path;

    #[test]
    fn redacts_webhook_secret_paths_only() {
        assert_eq!(
            redacted_trace_path("/webhooks/cwh_secret_token"),
            "/webhooks/[redacted]"
        );
        assert_eq!(
            redacted_trace_path("/api/service-accounts/1/webhooks"),
            "/api/service-accounts/1/webhooks"
        );
    }
}
