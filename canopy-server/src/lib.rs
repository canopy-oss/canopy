mod config;
mod logging;
pub mod openapi;
pub mod routes;
mod state;
#[cfg(feature = "web")]
mod web;

pub use config::Config;
pub use logging::{DEFAULT_LOG_FILTER, LogFormat, ParseLogFormatError, init_tracing};
pub use state::{create_tenant_setup_link, run_migrations, run_worker};

pub async fn router() -> anyhow::Result<axum::Router> {
    let config = Config::load()?;

    router_with_config(&config).await
}

pub async fn router_with_config(config: &Config) -> anyhow::Result<axum::Router> {
    router_with_shutdown(config, tokio_util::sync::CancellationToken::new()).await
}

pub async fn router_with_shutdown(
    config: &Config,
    shutdown: tokio_util::sync::CancellationToken,
) -> anyhow::Result<axum::Router> {
    let state = state::AppState::new_with_shutdown(config, shutdown).await?;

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

#[cfg(feature = "web")]
fn frontend_tenant_index() -> axum::Router {
    match std::env::var_os("CANOPY_NSH_WEB_DIR") {
        Some(dir) => web::index_router(std::path::PathBuf::from(dir)),
        None => web::embedded_index_router(),
    }
}

#[cfg(not(feature = "web"))]
fn frontend_tenant_index() -> axum::Router {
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
        plugins: state.plugins.clone(),
    };

    let api: axum::Router = routes::api().with_state(api_state).into();
    let plugin_assets = routes::plugin::router(state.plugins, state.disable_plugin_asset_cache);
    let events = routes::events::router(state.events, origins.clone());
    let live = routes::live::router(state.live, origins.clone());
    let agent_streams = routes::agents::stream_router(state.acp.clone());

    let attach_extensions = |r: axum::Router| {
        r.layer(axum::Extension(
            routes::extractors::origin::RequestOrigins::new(state.public_origin.clone()),
        ))
        .layer(axum::Extension(state.auth_cookies))
        .layer(axum::Extension(state.auth.clone()))
        .layer(axum::Extension(state.passkeys.clone()))
        .layer(axum::Extension(state.oauth_consent.clone()))
        .layer(axum::Extension(state.oauth_resource.clone()))
        .layer(axum::Extension(state.bearer_auth.clone()))
        .layer(axum::Extension(state.sessions.clone()))
        .layer(axum::Extension(state.bootstrap.clone()))
    };

    let tenant_scoped = attach_extensions(
        frontend_tenant_index()
            .merge(api.clone())
            .merge(plugin_assets.clone())
            .merge(events.clone())
            .merge(live.clone())
            .merge(agent_streams.clone()),
    )
    .route_layer(axum::middleware::from_fn(record_matched_path));

    attach_extensions(
        router
            .merge(api)
            .merge(routes::passkey::router(origins.clone()))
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
                            tracing::Span::current().record("tenant", tenant.as_str());

                            request
                                .extensions_mut()
                                .insert(routes::extractors::session::ScopedTenantSlug(tenant));
                        }

                        tower::ServiceExt::oneshot(&mut inner, request).await
                    }
                }),
            )
            .merge(routes::webhooks::trigger_router(state.webhooks))
            .merge(plugin_assets)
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
    .route_layer(axum::middleware::from_fn(record_matched_path))
    .layer(
        tower_http::trace::TraceLayer::new_for_http()
            .make_span_with(|request: &axum::http::Request<_>| {
                let request_id = request
                    .headers()
                    .get(&REQUEST_ID_HEADER)
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or("-");

                let path = redacted_trace_path(request.uri().path());

                // Callback query strings and webhook paths contain secrets.
                if is_health_path(path) {
                    tracing::debug_span!(
                        "request",
                        request_id = %request_id,
                        method = %request.method(),
                        path = path,
                        matched_path = tracing::field::Empty,
                        tenant = tracing::field::Empty,
                        tenant_id = tracing::field::Empty,
                        user_id = tracing::field::Empty,
                        auth = tracing::field::Empty,
                    )
                } else {
                    tracing::info_span!(
                        "request",
                        request_id = %request_id,
                        method = %request.method(),
                        path = path,
                        matched_path = tracing::field::Empty,
                        tenant = tracing::field::Empty,
                        tenant_id = tracing::field::Empty,
                        user_id = tracing::field::Empty,
                        auth = tracing::field::Empty,
                    )
                }
            })
            .on_response(
                |response: &axum::http::Response<_>,
                 latency: std::time::Duration,
                 span: &tracing::Span| {
                    let status = response.status().as_u16();
                    let latency_ms = latency.as_millis() as u64;

                    if span.is_disabled()
                        || span
                            .metadata()
                            .is_some_and(|meta| *meta.level() == tracing::Level::DEBUG)
                    {
                        tracing::debug!(status, latency_ms, "finished processing request");
                    } else {
                        tracing::info!(status, latency_ms, "finished processing request");
                    }
                },
            ),
    )
    .layer(tower_http::request_id::PropagateRequestIdLayer::new(
        REQUEST_ID_HEADER,
    ))
    .layer(tower_http::request_id::SetRequestIdLayer::new(
        REQUEST_ID_HEADER,
        tower_http::request_id::MakeRequestUuid,
    ))
}

const REQUEST_ID_HEADER: axum::http::HeaderName =
    axum::http::HeaderName::from_static("x-request-id");

async fn record_matched_path(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if let Some(matched) = request.extensions().get::<axum::extract::MatchedPath>() {
        tracing::Span::current().record("matched_path", matched.as_str());
    }

    next.run(request).await
}

fn is_health_path(path: &str) -> bool {
    path == "/api/health" || path.ends_with("/api/health")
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
    use canopy_services::object_storage::ObjectStorageConfig;
    use tokio_util::sync::CancellationToken;

    use super::{
        Config, REQUEST_ID_HEADER, is_health_path, redacted_trace_path, router_with_shutdown,
        run_migrations, run_worker,
    };

    #[test]
    fn identifies_health_probe_paths() {
        assert!(is_health_path("/api/health"));
        assert!(is_health_path("/t/acme/api/health"));
        assert!(!is_health_path("/api/healthcheck"));
        assert!(!is_health_path("/api/bootstrap"));
    }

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

    #[tokio::test]
    async fn migrate_initializes_schema_for_non_migrating_server_and_standalone_worker() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("canopy.db");

        let mut config = Config {
            allow_insecure_loopback: true,
            public_origin: "http://localhost:3000".parse().unwrap(),
            data_dir: dir.path().to_path_buf(),
            object_storage: ObjectStorageConfig::Disk {
                directory: dir.path().join("files"),
            },
            ..Config::default()
        };

        config.database.url = format!("sqlite://{}", db_path.display());
        config.database.migrate_on_startup = false;
        config.worker.enabled = false;
        config.plugin_cache.directory = dir.path().join("plugin-cache");
        config.default_plugins.include_shipped = false;

        // Before `migrate`, both non-migrating `serve` and `worker` fail schema validation.
        assert!(
            router_with_shutdown(&config, CancellationToken::new())
                .await
                .is_err()
        );

        assert!(run_worker(&config, CancellationToken::new()).await.is_err());

        // Single-shot `migrate` prepares the database and first-party OAuth clients.
        run_migrations(&config).await.unwrap();

        // Non-migrating `serve` and standalone `worker` now pass schema validation.
        let server_shutdown = CancellationToken::new();

        let app = router_with_shutdown(&config, server_shutdown.clone())
            .await
            .unwrap();

        let generated_response = tower::ServiceExt::oneshot(
            app.clone(),
            axum::http::Request::get("/api/health")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

        let generated_id = generated_response
            .headers()
            .get(&REQUEST_ID_HEADER)
            .and_then(|value| value.to_str().ok())
            .expect("x-request-id header generated");

        assert!(uuid::Uuid::parse_str(generated_id).is_ok());

        let echoed_response = tower::ServiceExt::oneshot(
            app,
            axum::http::Request::get("/api/health")
                .header(&REQUEST_ID_HEADER, "req-test-123")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

        assert_eq!(
            echoed_response
                .headers()
                .get(&REQUEST_ID_HEADER)
                .and_then(|value| value.to_str().ok()),
            Some("req-test-123")
        );

        server_shutdown.cancel();

        let worker_shutdown = CancellationToken::new();
        worker_shutdown.cancel();

        run_worker(&config, worker_shutdown).await.unwrap();
    }

    fn write_test_default_plugin(dir: &std::path::Path, name: &str, version: &str) {
        use flate2::{Compression, GzBuilder};

        std::fs::create_dir_all(dir).unwrap();

        let gz = GzBuilder::new()
            .mtime(0)
            .write(Vec::new(), Compression::default());

        let mut builder = tar::Builder::new(gz);

        let pkg = format!(
            r#"{{"name":"{name}","version":"{version}","canopy":{{"displayName":"Workspace"}}}}"#
        );

        let entries: [(&str, &[u8]); 2] = [
            ("package/package.json", pkg.as_bytes()),
            ("package/dist/files/frontend.js", b"export default 1;"),
        ];

        for (path, bytes) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();

            builder.append_data(&mut header, path, bytes).unwrap();
        }

        let tgz = builder.into_inner().unwrap().finish().unwrap();
        let file_name = format!(
            "{}-{version}.tgz",
            name.replace('/', "-").trim_start_matches('@')
        );

        std::fs::write(dir.join(file_name), tgz).unwrap();
    }

    #[tokio::test]
    async fn zeroconf_local_startup_fails_when_root_plugin_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("canopy.db");

        let mut config = Config {
            allow_insecure_loopback: true,
            zeroconf_local: true,
            public_origin: "http://localhost:3000".parse().unwrap(),
            data_dir: dir.path().to_path_buf(),
            object_storage: ObjectStorageConfig::Disk {
                directory: dir.path().join("files"),
            },
            ..Config::default()
        };

        config.database.url = format!("sqlite://{}", db_path.display());
        config.database.migrate_on_startup = true;
        config.worker.enabled = false;
        config.plugin_cache.directory = dir.path().join("plugin-cache");
        config.default_plugins.include_shipped = false;

        let shutdown = CancellationToken::new();
        let err = router_with_shutdown(&config, shutdown)
            .await
            .expect_err("startup without root plugin must fail");

        assert!(format!("{err:#}").contains("@canopy/plugin-workspace"));
    }

    #[tokio::test]
    async fn zeroconf_passkey_tenant_supports_setup_link_and_login_page() {
        use axum::{
            body::Body,
            http::{Request, StatusCode, header},
        };
        use tower::ServiceExt;

        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("canopy.db");
        let plugins_dir = dir.path().join("plugins");

        write_test_default_plugin(&plugins_dir, "@canopy/plugin-workspace", "1.0.0");

        let mut config = Config {
            allow_insecure_loopback: true,
            zeroconf_local: true,
            public_origin: "http://localhost:3000".parse().unwrap(),
            data_dir: dir.path().to_path_buf(),
            object_storage: ObjectStorageConfig::Disk {
                directory: dir.path().join("files"),
            },
            ..Config::default()
        };

        config.database.url = format!("sqlite://{}", db_path.display());
        config.database.migrate_on_startup = true;
        config.worker.enabled = false;
        config.plugin_cache.directory = dir.path().join("plugin-cache");
        config.default_plugins.include_shipped = false;
        config.default_plugins.directory = Some(plugins_dir);

        let shutdown = CancellationToken::new();
        let app = router_with_shutdown(&config, shutdown.clone())
            .await
            .unwrap();

        // `canopy-server tenant setup` mints a valid one-time setup link for `default`.
        let link = super::create_tenant_setup_link(&config, None)
            .await
            .unwrap();

        assert_eq!(link.tenant_slug.as_ref(), "default");

        let token = link
            .url
            .split("token=")
            .nth(1)
            .expect("setup url has token query param");

        let setup_page = app
            .clone()
            .oneshot(
                Request::get(format!("/auth/passkey/setup?token={token}"))
                    .header(header::HOST, "localhost:3000")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(setup_page.status(), StatusCode::OK);

        let reg_start = app
            .clone()
            .oneshot(
                Request::post("/api/auth/passkey/register/start")
                    .header(header::HOST, "localhost:3000")
                    .header(header::ORIGIN, "http://localhost:3000")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(format!(r#"{{"token":"{token}"}}"#)))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(reg_start.status(), StatusCode::OK);

        // `POST /api/auth/login?tenant_slug=default` routes to `/auth/passkey?state=...`.
        let login_resp = app
            .clone()
            .oneshot(
                Request::post("/api/auth/login?tenant_slug=default")
                    .header(header::HOST, "localhost:3000")
                    .header(header::ORIGIN, "http://localhost:3000")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(login_resp.status(), StatusCode::OK);

        let login_cookie = login_resp.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();

        let login_body = http_body_util::BodyExt::collect(login_resp.into_body())
            .await
            .unwrap()
            .to_bytes();

        let login_json: serde_json::Value = serde_json::from_slice(&login_body).unwrap();
        let auth_url = login_json["authorization_url"].as_str().unwrap();

        assert!(auth_url.starts_with("http://localhost:3000/auth/passkey?state="));

        let path_and_query = auth_url.strip_prefix("http://localhost:3000").unwrap();

        let passkey_page = app
            .oneshot(
                Request::get(path_and_query)
                    .header(header::HOST, "localhost:3000")
                    .header(header::COOKIE, login_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(passkey_page.status(), StatusCode::OK);

        shutdown.cancel();
    }

    #[tokio::test]
    async fn static_passkey_tenant_bootstraps_owner_alongside_oidc_tenants() {
        use axum::{
            body::Body,
            http::{Request, StatusCode, header},
        };
        use tower::ServiceExt;

        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("canopy.db");
        let plugins_dir = dir.path().join("plugins");

        write_test_default_plugin(&plugins_dir, "@canopy/plugin-workspace", "1.0.0");

        let mut config = Config {
            allow_insecure_loopback: true,
            public_origin: "http://localhost:3000".parse().unwrap(),
            data_dir: dir.path().to_path_buf(),
            object_storage: ObjectStorageConfig::Disk {
                directory: dir.path().join("files"),
            },
            tenants: vec![
                serde_json::from_value(serde_json::json!({
                    "slug": "default",
                    "auth": { "type": "passkey" }
                }))
                .unwrap(),
                serde_json::from_value(serde_json::json!({
                    "slug": "acme",
                    "auth": {
                        "type": "oidc",
                        "issuer_url": "http://localhost:8080/realms/canopy-dev",
                        "client_id": "canopy-web",
                        "client_secret": "canopy-dev-client-secret"
                    }
                }))
                .unwrap(),
            ],
            ..Config::default()
        };

        config.database.url = format!("sqlite://{}", db_path.display());
        config.database.migrate_on_startup = true;
        config.worker.enabled = false;
        config.plugin_cache.directory = dir.path().join("plugin-cache");
        config.default_plugins.include_shipped = false;
        config.default_plugins.directory = Some(plugins_dir);

        let shutdown = CancellationToken::new();
        let app = router_with_shutdown(&config, shutdown.clone())
            .await
            .unwrap();

        let link = super::create_tenant_setup_link(&config, Some("default"))
            .await
            .unwrap();

        assert_eq!(link.tenant_slug.as_ref(), "default");

        // Running `tenant setup` without plugin dirs must not touch existing default plugins.
        use canopy_server_repositories::plugin::PluginRepository;

        let db = canopy_server_repositories_seaorm::connect(&config.database.url)
            .await
            .unwrap();

        let repo = canopy_server_repositories_seaorm::SeaOrmPluginRepository::new(db);
        let digest = canopy_protocol::PluginDigest::new(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        )
        .unwrap();

        repo.touch_plugin_blob(&digest, chrono::Utc::now())
            .await
            .unwrap();

        repo.upsert_default_plugin(canopy_server_repositories::plugin::NewInstalledPlugin {
            name: "@canopy/plugin-chat".parse().unwrap(),
            version: "1.0.0".parse().unwrap(),
            display_name: Some("Channel".into()),
            description: None,
            config_schema: None,
            digest,
        })
        .await
        .unwrap();

        let _ = super::create_tenant_setup_link(&config, Some("default"))
            .await
            .unwrap();

        let defaults = repo.list_default_plugins().await.unwrap();

        assert_eq!(defaults.len(), 2);

        assert!(
            defaults
                .iter()
                .any(|p| p.name.as_str() == "@canopy/plugin-chat")
        );

        assert!(
            defaults
                .iter()
                .any(|p| p.name.as_str() == "@canopy/plugin-workspace")
        );

        let unscoped_callback = app
            .clone()
            .oneshot(
                Request::get("/api/auth/callback?state=abc&code=123")
                    .header(header::HOST, "localhost:3000")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(unscoped_callback.status(), StatusCode::NOT_FOUND);

        #[cfg(feature = "web")]
        for tenant_path in ["/t/default/", "/t/default"] {
            let tenant_page = app
                .clone()
                .oneshot(
                    Request::get(tenant_path)
                        .header(header::HOST, "localhost:3000")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();

            assert_eq!(
                tenant_page.status(),
                StatusCode::OK,
                "expected web shell for {tenant_path}"
            );
        }

        shutdown.cancel();
    }
}
