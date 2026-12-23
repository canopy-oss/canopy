use std::path::PathBuf;

use axum::{
    Router,
    http::{HeaderValue, header},
};
use tower::ServiceBuilder;
use tower_http::{
    services::{ServeDir, ServeFile},
    set_header::SetResponseHeaderLayer,
};

/// Builds the Axum router serving static web shell assets from `web_dir`.
pub(crate) fn router(web_dir: impl Into<PathBuf>) -> Router {
    let dir = web_dir.into();
    let no_store = SetResponseHeaderLayer::overriding(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );

    let index_service = || {
        ServiceBuilder::new()
            .layer(no_store.clone())
            .service(ServeFile::new(dir.join("index.html")))
    };

    let shell_js_service = ServiceBuilder::new()
        .layer(no_store.clone())
        .service(ServeFile::new(dir.join("shell.js")));

    let consent_service = ServiceBuilder::new()
        .layer(no_store.clone())
        .layer(SetResponseHeaderLayer::overriding(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        ))
        .service(ServeFile::new(dir.join("index.html")));

    Router::new()
        .route_service("/nsh-web/shell.js", shell_js_service)
        .nest_service("/nsh-web", ServeDir::new(&dir))
        .route_service("/", index_service())
        .route_service("/oauth/consent", consent_service)
        .layer(SetResponseHeaderLayer::appending(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("frame-ancestors 'none'"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("DENY"),
        ))
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use super::*;

    #[tokio::test]
    async fn serves_static_web_shell_and_assets_with_framing_headers() {
        let dir = tempfile::tempdir().unwrap();

        std::fs::write(
            dir.path().join("index.html"),
            "<!doctype html><title>Canopy</title>",
        )
        .unwrap();
        std::fs::write(dir.path().join("shell.js"), "export default () => null;").unwrap();
        std::fs::write(
            dir.path().join("nsh.js"),
            "export function createPlayer() {}",
        )
        .unwrap();

        let app = router(dir.path());

        let index_res = app
            .clone()
            .oneshot(Request::get("/").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(index_res.status(), StatusCode::OK);
        assert_eq!(
            index_res.headers().get(header::X_FRAME_OPTIONS).unwrap(),
            "DENY"
        );
        assert_eq!(
            index_res
                .headers()
                .get(header::CONTENT_SECURITY_POLICY)
                .unwrap(),
            "frame-ancestors 'none'",
        );
        assert_eq!(
            index_res.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );

        let body = index_res.into_body().collect().await.unwrap().to_bytes();
        assert!(String::from_utf8(body.to_vec()).unwrap().contains("Canopy"));

        let consent_res = app
            .clone()
            .oneshot(Request::get("/oauth/consent").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(consent_res.status(), StatusCode::OK);

        let shell_res = app
            .clone()
            .oneshot(
                Request::get("/nsh-web/shell.js")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(shell_res.status(), StatusCode::OK);
        assert_eq!(
            shell_res.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );

        let nsh_res = app
            .oneshot(Request::get("/nsh-web/nsh.js").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(nsh_res.status(), StatusCode::OK);
    }
}
