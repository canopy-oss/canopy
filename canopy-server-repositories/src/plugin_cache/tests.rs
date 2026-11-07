//! Network-level startup/cache tests using a small in-process OCI registry.
use super::{PluginCacheConfig, prepare};
use axum::{
    Router,
    body::Body,
    extract::State,
    http::{Request, header},
    response::Response,
};
use canopy_plugin_package::{Entrypoint, PluginConfig, RUNTIME, SERVER_COMPONENT_PATH, layout};
use std::{
    path::PathBuf,
    sync::{
        Arc, RwLock,
        atomic::{AtomicU16, Ordering},
    },
};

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
    std::fs::create_dir_all(public.join("_server")).unwrap();
    std::fs::write(public.join(SERVER_COMPONENT_PATH), "component").unwrap();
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
        server_component: SERVER_COMPONENT_PATH.into(),
    };
    let output = directory.join(format!("layout-{version}-{text}"));
    layout::build(&public, &config, &output).unwrap();
    output
}

async fn registry(
    layout: PathBuf,
    cache: PathBuf,
) -> (
    PluginCacheConfig,
    RegistryState,
    tokio::task::JoinHandle<()>,
) {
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
    let config = PluginCacheConfig {
        root_plugin: format!("{host}/test/demo:1.0.0"),
        http_hosts: vec![host],
        directory: cache,
        max_bytes: 1024 * 1024,
    };
    (config, state, task)
}

#[tokio::test]
async fn startup_reuse_and_offline_fallback() {
    let temp = tempfile::tempdir().unwrap();
    let first = fixture(temp.path(), "1.0.0", "first");
    let (config, _, task) = registry(first, temp.path().join("cache")).await;
    let prepared = prepare(&config).await.unwrap();
    assert!(
        prepare(&config).await.is_err(),
        "cache ownership must be exclusive"
    );
    let expected = prepared.record.digest.clone();
    assert!(!prepared.directory.join("assets.tar.gz").exists());
    assert_eq!(
        std::fs::read_dir(config.directory.join("staging"))
            .unwrap()
            .count(),
        0
    );
    drop(prepared);
    let prepared = prepare(&config).await.unwrap();
    assert_eq!(prepared.record.digest, expected);
    drop(prepared);
    task.abort();
    let _ = task.await;
    let prepared = prepare(&config).await.unwrap();
    assert_eq!(prepared.record.digest, expected);
    let directory = prepared.directory.clone();
    drop(prepared);
    std::fs::write(directory.join("files/assets/app.js"), "corrupt").unwrap();
    assert!(
        prepare(&config).await.is_err(),
        "corrupt offline bundles cannot be used"
    );
    std::fs::remove_dir_all(directory).unwrap();
    assert!(
        prepare(&config).await.is_err(),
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
    let prepared = prepare(&config).await.unwrap();
    let old_directory = prepared.directory.clone();
    drop(prepared);
    state.status.store(404, Ordering::Relaxed);
    assert!(prepare(&config).await.is_err(), "404 must not fall back");
    state.status.store(200, Ordering::Relaxed);
    *state.layout.write().unwrap() = second;
    assert!(
        prepare(&config)
            .await
            .unwrap_err()
            .to_string()
            .contains("prepare root plugin")
    );
    assert_eq!(
        std::fs::read_dir(config.directory.join("staging"))
            .unwrap()
            .count(),
        0
    );
    *state.layout.write().unwrap() = next;
    config.root_plugin = config.root_plugin.replace(":1.0.0", ":2.0.0");
    config.max_bytes = 1;
    assert!(prepare(&config).await.is_err());
    config.max_bytes = 1024 * 1024;
    let prepared = prepare(&config).await.unwrap();
    let active_size = walkdir::WalkDir::new(&prepared.directory)
        .into_iter()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| entry.metadata().unwrap().len())
        .sum::<u64>();
    drop(prepared);
    config.max_bytes = active_size;
    let prepared = prepare(&config).await.unwrap();
    assert!(!old_directory.exists());
    assert!(prepared.directory.is_dir());
    assert_eq!(
        std::fs::read_dir(config.directory.join("references"))
            .unwrap()
            .count(),
        1
    );
    task.abort();
}

#[tokio::test]
async fn repository_inventory_and_shared_cache_ownership() {
    use super::CachedPluginRepository;
    use crate::plugin_store::PluginRepository;
    use tokio::io::AsyncReadExt;

    let temp = tempfile::tempdir().unwrap();
    let layout = fixture(temp.path(), "1.0.0", "verified");
    let (config, _, task) = registry(layout, temp.path().join("cache")).await;
    let repository = CachedPluginRepository::connect(&config).await.unwrap();
    let shared = repository.clone();
    drop(repository);
    assert!(CachedPluginRepository::connect(&config).await.is_err());
    assert_eq!(shared.root().await.unwrap().name, "demo");
    let mut reader = shared
        .open("demo", "1.0.0", "assets/app.js")
        .await
        .unwrap()
        .unwrap();
    let mut content = String::new();
    reader.read_to_string(&mut content).await.unwrap();
    assert_eq!(content, "verified");
    for (name, version, path) in [
        ("other", "1.0.0", "index.html"),
        ("demo", "2.0.0", "index.html"),
        ("demo", "1.0.0", "record.json"),
        ("demo", "1.0.0", "../record.json"),
        ("demo", "1.0.0", "assets/%2e%2e/record.json"),
    ] {
        assert!(shared.asset(name, version, path).await.unwrap().is_none());
        assert!(shared.open(name, version, path).await.unwrap().is_none());
    }
    drop(shared);
    assert!(CachedPluginRepository::connect(&config).await.is_ok());
    task.abort();
}
