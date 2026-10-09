//! Network-level startup/cache tests using a small in-process OCI registry.
use crate::{
    config::{Cache, Config, Registry},
    plugin,
    state::AppState,
};
use axum::{
    Router,
    body::Body,
    extract::State,
    http::{Request, StatusCode, header},
    response::Response,
};
use canopy_plugin_package::{Entrypoint, PluginConfig, RUNTIME, layout};
use canopy_server_repositories::object_store::*;
use http_body_util::BodyExt;
use std::{
    path::PathBuf,
    sync::{
        Arc, RwLock,
        atomic::{AtomicU16, Ordering},
    },
};
use tower::ServiceExt;

#[derive(Clone)]
struct RegistryState {
    layout: Arc<RwLock<PathBuf>>,
    status: Arc<AtomicU16>,
}
async fn registry_response(State(state): State<RegistryState>, request: Request<Body>) -> Response {
    let status = state.status.load(Ordering::Relaxed);
    if status != 200 {
        return Response::builder()
            .status(status)
            .body(Body::from(
                r#"{"errors":[{"code":"MANIFEST_UNKNOWN","message":"missing"}]}"#,
            ))
            .unwrap();
    }
    let path = request.uri().path();
    if path == "/v2/" || path == "/v2" {
        return Response::new(Body::empty());
    }
    let directory = state.layout.read().unwrap().clone();
    if path.contains("/manifests/") {
        let (bytes, _) = layout::read(&directory).unwrap();
        return Response::builder()
            .header(
                header::CONTENT_TYPE,
                "application/vnd.oci.image.manifest.v1+json",
            )
            .header(
                "Docker-Content-Digest",
                canopy_plugin_package::digest(&bytes),
            )
            .body(Body::from(bytes))
            .unwrap();
    }
    if let Some((_, digest)) = path.split_once("/blobs/")
        && let Ok(hex) = canopy_plugin_package::digest_hex(digest)
        && let Ok(bytes) = std::fs::read(directory.join("blobs/sha256").join(hex))
    {
        return Response::builder()
            .header("Docker-Content-Digest", digest)
            .body(Body::from(bytes))
            .unwrap();
    }
    Response::builder().status(404).body(Body::empty()).unwrap()
}

fn fixture(directory: &std::path::Path, version: &str, text: &str) -> PathBuf {
    let public = directory.join(format!("public-{version}-{text}"));
    std::fs::create_dir_all(public.join("assets")).unwrap();
    std::fs::write(public.join("assets/app.js"), text).unwrap();
    std::fs::write(public.join("assets/app.wasm"), "wasm").unwrap();
    std::fs::write(
        public.join("index.html"),
        format!(r#"<!doctype html><html><head><title>{text}</title></head><body><div id="main"></div><script type="module" src="/plugins/demo/{version}/files/assets/app.js"></script></body></html>"#),
    ).unwrap();
    let config = PluginConfig {
        schema: 1,
        name: "demo".into(),
        version: version.into(),
        description: None,
        runtime: RUNTIME.into(),
        asset_base_path: PluginConfig::base_path("demo", version),
        entrypoint: Entrypoint {
            module: "assets/app.js".into(),
            wasm: "assets/app.wasm".into(),
        },
    };
    let output = directory.join(format!("layout-{version}-{text}"));
    layout::build(&public, &config, &output).unwrap();
    output
}

async fn registry(
    layout: PathBuf,
    cache: PathBuf,
) -> (Config, RegistryState, tokio::task::JoinHandle<()>) {
    let state = RegistryState {
        layout: Arc::new(RwLock::new(layout)),
        status: Arc::new(AtomicU16::new(200)),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let router = Router::new()
        .fallback(registry_response)
        .with_state(state.clone());
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let config = Config {
        root_plugin: format!("{host}/test/demo:1.0.0"),
        public_origin: None,
        registries: vec![Registry {
            host,
            plain_http: true,
        }],
        plugin_cache: Cache {
            directory: cache,
            max_bytes: 1024 * 1024,
        },
    };
    (config, state, task)
}

struct UnusedRepository;
#[async_trait::async_trait]
impl ObjectRepository for UnusedRepository {
    async fn put(&self, _: Put) -> Result<Object, ObjectRepositoryError> {
        unreachable!()
    }
    async fn get(&self, _: CompositeKey) -> Result<Option<Object>, ObjectRepositoryError> {
        unreachable!()
    }
    async fn query(&self, _: Query) -> Result<Vec<Object>, ObjectRepositoryError> {
        unreachable!()
    }
    async fn live_query(&self, _: Query) -> Result<Subscription<'_>, ObjectRepositoryError> {
        unreachable!()
    }
    async fn delete(&self, _: CompositeKey) -> Result<Option<Object>, ObjectRepositoryError> {
        unreachable!()
    }
}

#[tokio::test]
async fn startup_http_reuse_and_offline_fallback() {
    let temp = tempfile::tempdir().unwrap();
    let first = fixture(temp.path(), "1.0.0", "first");
    let (config, _, task) = registry(first, temp.path().join("cache")).await;
    let prepared = plugin::prepare(&config).await.unwrap();
    assert!(
        plugin::prepare(&config).await.is_err(),
        "cache ownership must be exclusive"
    );
    let expected = prepared.record.digest.clone();
    assert!(!prepared.directory.join("assets.tar.gz").exists());
    assert_eq!(
        std::fs::read_dir(config.plugin_cache.directory.join("staging"))
            .unwrap()
            .count(),
        0
    );
    let plugin = Arc::new(prepared);
    let proxied_app = crate::app::router(AppState {
        plugin: plugin.clone(),
        public_origin: Some("http://localhost:3000".into()),
        _object_repository: Arc::new(UnusedRepository),
    });
    let app = crate::app::router(AppState {
        plugin,
        public_origin: None,
        _object_repository: Arc::new(UnusedRepository),
    });
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/runtime/root")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        !response
            .headers()
            .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN)
    );
    let root: serde_json::Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(root["digest"], expected);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/plugins/demo/1.0.0/")
                .header(header::HOST, "localhost:3000")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert!(
        response.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .starts_with("sandbox allow-scripts;")
    );
    let policy = response.headers()[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap();
    assert!(policy.contains("connect-src http://localhost:3000/plugins/demo/1.0.0/files/ https://localhost:3000/plugins/demo/1.0.0/files/;"));
    assert!(policy.contains("script-src 'unsafe-inline'"));
    assert_eq!(response.headers()[header::CONTENT_TYPE], "text/html");
    let html = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(
        html.as_ref(),
        std::fs::read(
            config
                .plugin_cache
                .directory
                .join("bundles")
                .join(canopy_plugin_package::digest_hex(&expected).unwrap())
                .join("files/index.html")
        )
        .unwrap()
    );
    assert!(
        std::str::from_utf8(&html)
            .unwrap()
            .contains("<title>first</title>")
    );
    let response = proxied_app
        .oneshot(
            Request::builder()
                .uri("/plugins/demo/1.0.0/")
                // Dioxus rewrites Host to the backend's address.
                .header(header::HOST, "127.0.0.1:3001")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let policy = response.headers()[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap();
    assert!(policy.contains("connect-src http://localhost:3000/plugins/demo/1.0.0/files/;"));
    assert!(!policy.contains("127.0.0.1:3001"));
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/plugins/demo/1.0.0/files/assets/app.wasm")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/wasm");
    assert_eq!(response.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
    let etag = response.headers()[header::ETAG].clone();
    assert_eq!(
        response.headers()[header::CONTENT_SECURITY_POLICY],
        "sandbox; default-src 'none'"
    );
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/plugins/demo/1.0.0/files/assets/app.wasm")
                .header(header::IF_NONE_MATCH, etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/plugins/demo/1.0.0/files/record.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    drop(app);
    let prepared = plugin::prepare(&config).await.unwrap();
    assert_eq!(prepared.record.digest, expected);
    drop(prepared);
    task.abort();
    let _ = task.await;
    let prepared = plugin::prepare(&config).await.unwrap();
    assert_eq!(prepared.record.digest, expected);
    let directory = prepared.directory.clone();
    drop(prepared);
    std::fs::write(directory.join("files/assets/app.js"), "corrupt").unwrap();
    assert!(
        plugin::prepare(&config).await.is_err(),
        "corrupt offline bundles cannot be used"
    );
    std::fs::remove_dir_all(directory).unwrap();
    assert!(
        plugin::prepare(&config).await.is_err(),
        "missing offline bundles cannot be used"
    );
}

#[tokio::test]
async fn rejection_version_conflict_budget_and_eviction() {
    let temp = tempfile::tempdir().unwrap();
    let first = fixture(temp.path(), "1.0.0", "first");
    let second = fixture(temp.path(), "1.0.0", "changed");
    let next = fixture(temp.path(), "2.0.0", "next");
    let (mut config, state, task) = registry(first, temp.path().join("cache")).await;
    let prepared = plugin::prepare(&config).await.unwrap();
    let old_directory = prepared.directory.clone();
    drop(prepared);
    state.status.store(404, Ordering::Relaxed);
    assert!(
        plugin::prepare(&config).await.is_err(),
        "404 must not fall back"
    );
    state.status.store(200, Ordering::Relaxed);
    *state.layout.write().unwrap() = second;
    assert!(
        plugin::prepare(&config)
            .await
            .unwrap_err()
            .to_string()
            .contains("prepare root plugin")
    );
    assert_eq!(
        std::fs::read_dir(config.plugin_cache.directory.join("staging"))
            .unwrap()
            .count(),
        0
    );
    *state.layout.write().unwrap() = next;
    config.root_plugin = config.root_plugin.replace(":1.0.0", ":2.0.0");
    config.plugin_cache.max_bytes = 1;
    assert!(plugin::prepare(&config).await.is_err());
    config.plugin_cache.max_bytes = 1024 * 1024;
    let prepared = plugin::prepare(&config).await.unwrap();
    let active_size = walkdir::WalkDir::new(&prepared.directory)
        .into_iter()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| entry.metadata().unwrap().len())
        .sum::<u64>();
    drop(prepared);
    config.plugin_cache.max_bytes = active_size;
    let prepared = plugin::prepare(&config).await.unwrap();
    assert!(!old_directory.exists());
    assert!(prepared.directory.is_dir());
    assert_eq!(
        std::fs::read_dir(config.plugin_cache.directory.join("references"))
            .unwrap()
            .count(),
        1
    );
    task.abort();
}
