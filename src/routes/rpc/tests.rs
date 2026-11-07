use std::{path::PathBuf, sync::Arc};

use axum::{
    Extension, Router,
    body::Body,
    extract::State,
    http::{Request, StatusCode, header},
    response::Response,
};
use canopy_plugin_package::{Entrypoint, PluginConfig, RUNTIME, SERVER_COMPONENT_PATH, layout};
use canopy_rpc::{RpcRequest, RpcResponse};
use canopy_server_repositories::plugin_cache::{CachedPluginRepository, PluginCacheConfig};
use canopy_services::{plugin::PluginService, rpc::RpcService};
use dioxus::server::{DioxusRouterExt, FullstackState};
use http_body_util::BodyExt;
use tower::ServiceExt;

async fn registry(State(layout): State<PathBuf>, request: Request<Body>) -> Response {
    let path = request.uri().path();
    if path == "/v2/" || path == "/v2" {
        return Response::new(Body::empty());
    }

    if path.contains("/manifests/") {
        let (bytes, _) = layout::read(&layout).unwrap();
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
        && let Ok(bytes) = std::fs::read(layout.join("blobs/sha256").join(hex))
    {
        return Response::new(Body::from(bytes));
    }

    Response::builder().status(404).body(Body::empty()).unwrap()
}

async fn call(app: Router, function: &str, data: serde_json::Value) -> RpcResponse {
    let request_id = uuid::Uuid::new_v4();
    let envelope = RpcRequest {
        request_id,
        function: function.into(),
        data,
    };
    let response = app
        .oneshot(
            Request::post("/api/rpc")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::to_vec(&serde_json::json!({ "data": envelope })).unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let response: RpcResponse = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(response.request_id, request_id);

    response
}

/// Uses the actual Rust component, OCI distribution, verified cache, Wasmtime,
/// and Dioxus HTTP serialization. No registry or database daemon is required.
#[tokio::test]
#[ignore = "build hello_world with --bin hello_world --release --target wasm32-wasip2 --no-default-features --features server first"]
async fn live_wasm_rpc_through_oci_cache_and_http() {
    let component = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("plugins/hello_world/target/wasm32-wasip2/release/hello_world.wasm");
    assert!(
        component.is_file(),
        "build the hello_world server component first"
    );
    let temp = tempfile::tempdir().unwrap();
    let public = temp.path().join("public");
    std::fs::create_dir_all(public.join("_server")).unwrap();
    std::fs::write(public.join("index.html"), "<html></html>").unwrap();
    std::fs::write(public.join("app.js"), "").unwrap();
    std::fs::write(public.join("app.wasm"), "browser placeholder").unwrap();
    std::fs::copy(component, public.join(SERVER_COMPONENT_PATH)).unwrap();
    let config = PluginConfig {
        schema: 1,
        name: "hello_world".into(),
        version: "0.1.0".into(),
        description: None,
        runtime: RUNTIME.into(),
        asset_base_path: PluginConfig::base_path("hello_world", "0.1.0"),
        entrypoint: Entrypoint {
            module: "app.js".into(),
            wasm: "app.wasm".into(),
        },
        server_component: SERVER_COMPONENT_PATH.into(),
    };
    let layout_path = temp.path().join("layout");
    layout::build(&public, &config, &layout_path).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let registry_task = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new().fallback(registry).with_state(layout_path),
        )
        .await
        .unwrap();
    });
    let cache = PluginCacheConfig {
        root_plugin: format!("{address}/canopy/hello-world:0.1.0"),
        http_hosts: vec![address.to_string()],
        directory: temp.path().join("cache"),
        max_bytes: 32 * 1024 * 1024,
    };
    let repository = CachedPluginRepository::connect(&cache).await.unwrap();
    drop(repository);
    registry_task.abort();
    let _ = registry_task.await;

    // A restart with the registry offline must use the complete verified bundle.
    let repository = CachedPluginRepository::connect(&cache).await.unwrap();
    let service = Arc::new(RpcService::new(&repository).await.unwrap());
    let files = Arc::new(PluginService::new(Box::new(repository), None));
    let app = Router::new()
        .register_server_functions()
        .with_state(FullstackState::headless())
        .merge(crate::routes::plugin::router(files))
        .layer(Extension(service));
    let (first, second) = tokio::join!(
        call(
            app.clone(),
            "echo",
            serde_json::json!({"message": "live α"})
        ),
        call(
            app.clone(),
            "echo",
            serde_json::json!({"message": "second request"})
        ),
    );
    assert_eq!(first.code, Some(200));
    assert_eq!(
        first.data,
        serde_json::json!({"message": "Hello from server Wasm! You sent: live α"})
    );
    assert_eq!(second.code, Some(200));
    assert_eq!(
        second.data,
        serde_json::json!({"message": "Hello from server Wasm! You sent: second request"})
    );
    let unknown = call(app.clone(), "missing", serde_json::json!({})).await;
    assert_eq!(unknown.code, Some(404));
    assert!(unknown.data["error"].as_str().unwrap().contains("missing"));
    let invalid = call(app.clone(), "echo", serde_json::json!({"message": 42})).await;
    assert_eq!(invalid.code, Some(400));
    let response = app
        .oneshot(
            Request::get("/plugins/hello_world/0.1.0/files/_server/plugin.wasm")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}
