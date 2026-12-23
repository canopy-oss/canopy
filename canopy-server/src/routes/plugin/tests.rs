use axum::http::Request;
use canopy_plugin_cache::MockPluginCache;
use tower::ServiceExt;

use super::*;

#[tokio::test]
async fn streams_plugin_frontend_files_with_cache_and_sandbox_headers() {
    let mut cache = MockPluginCache::new();

    cache.expect_open().returning(|identity, path| {
        assert_eq!(identity.name.as_str(), "canopy/hello_world");
        assert_eq!(identity.version.as_str(), "1.0.0");

        let content = match path.to_string().as_str() {
            "frontend.js" => "console.log('plugin');",
            _ => return Ok(None),
        };

        Ok(Some(Box::new(std::io::Cursor::new(
            content.as_bytes().to_vec(),
        ))))
    });

    let app = router(Arc::new(PluginAssetService::new(Arc::new(cache))), false);

    let response = app
        .oneshot(
            Request::get("/plugins/canopy/hello_world/1.0.0/files/frontend.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);

    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "public, max-age=31536000, immutable",
    );

    assert_eq!(
        response.headers()[header::CONTENT_SECURITY_POLICY],
        "sandbox; default-src 'none'",
    );
}

#[tokio::test]
async fn disables_plugin_frontend_cache_when_configured() {
    let mut cache = MockPluginCache::new();

    cache.expect_open().returning(|_, path| {
        let content = match path.to_string().as_str() {
            "frontend.js" => "console.log('plugin');",
            _ => return Ok(None),
        };

        Ok(Some(Box::new(std::io::Cursor::new(
            content.as_bytes().to_vec(),
        ))))
    });

    let app = router(Arc::new(PluginAssetService::new(Arc::new(cache))), true);

    let response = app
        .oneshot(
            Request::get("/plugins/canopy/hello_world/1.0.0/files/frontend.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
}

#[tokio::test]
async fn server_modules_and_invalid_plugin_identifiers_never_reach_the_cache() {
    let app = router(
        Arc::new(PluginAssetService::new(Arc::new(MockPluginCache::new()))),
        false,
    );

    for path in [
        "/plugins/canopy/hello_world/1.0.0/files/server.js",
        "/plugins/canopy/hello_world/1.0.0/files/_server/plugin.js",
        "/plugins/Invalid/hello_world/1.0.0/files/frontend.js",
        "/plugins/canopy/hello_world/-invalid/files/frontend.js",
        "/plugins/canopy/hello_world/1.0.0/files/..%2Fsecret.txt",
    ] {
        let response = app
            .clone()
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::NOT_FOUND, "path: {path}");
    }
}
