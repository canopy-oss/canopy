use axum::http::Request;
use canopy_plugin_cache::MockPluginCache;
use http_body_util::BodyExt;
use tower::ServiceExt;

use super::*;

#[tokio::test]
async fn streams_namespaced_assets_and_keeps_the_document_sandboxed() {
    let mut cache = MockPluginCache::new();

    cache.expect_open().returning(|identity, path| {
        assert_eq!(identity.name.as_str(), "canopy/hello_world");
        assert_eq!(identity.version.as_str(), "1.0.0");

        let content = match path.to_string().as_str() {
            "index.html" => "<html>plugin</html>",
            "app.js" => "console.log('plugin');",
            _ => return Ok(None),
        };

        Ok(Some(Box::new(std::io::Cursor::new(
            content.as_bytes().to_vec(),
        ))))
    });

    let app = router(Arc::new(PluginAssetService::new(
        Arc::new(cache),
        Some("https://canopy.example".into()),
    )));

    let response = app
        .clone()
        .oneshot(
            Request::get("/plugins/canopy/hello_world/1.0.0/")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(response.headers()[header::REFERRER_POLICY], "no-referrer");

    let policy = response.headers()[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap();

    assert!(policy.contains("sandbox allow-scripts"));
    assert!(policy.contains("https://canopy.example/plugins/canopy/hello_world/1.0.0/files/"));
    assert!(policy.contains("frame-src https://canopy.example/plugins/;"));
    assert!(!policy.contains("frame-ancestors"));

    let body = response.into_body().collect().await.unwrap().to_bytes();

    assert_eq!(body.as_ref(), b"<html>plugin</html>");

    let response = app
        .oneshot(
            Request::get("/plugins/canopy/hello_world/1.0.0/files/app.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "public, max-age=31536000, immutable"
    );

    assert_eq!(
        response.headers()[header::CONTENT_SECURITY_POLICY],
        "sandbox; default-src 'none'"
    );
}

#[tokio::test]
async fn server_modules_and_invalid_plugin_identifiers_never_reach_the_cache() {
    let app = router(Arc::new(PluginAssetService::new(
        Arc::new(MockPluginCache::new()),
        None,
    )));

    for path in [
        "/plugins/canopy/hello_world/1.0.0/files/server.wasm",
        "/plugins/canopy/hello_world/1.0.0/files/_server/plugin.wasm",
        "/plugins/Invalid/hello_world/1.0.0/files/app.js",
        "/plugins/canopy/hello_world/-invalid/files/app.js",
    ] {
        let response = app
            .clone()
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
}
