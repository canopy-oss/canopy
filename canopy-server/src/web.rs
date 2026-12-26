use std::{path::PathBuf, sync::OnceLock};

use axum::{
    Router,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use tower::ServiceBuilder;
use tower_http::{
    services::{ServeDir, ServeFile},
    set_header::SetResponseHeaderLayer,
};

static EMBEDDED_INDEX_HTML: &[u8] = include_bytes!("../../canopy-app-web/index.html");
static EMBEDDED_NSH_JS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/nsh.js"));
static EMBEDDED_NSH_WASM_ZST: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/nsh.wasm.zst"));
static EMBEDDED_BRIDGE_JS: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/canopy_app_web_bridge.js"));
static EMBEDDED_BRIDGE_WASM_ZST: &[u8] = include_bytes!(concat!(
    env!("OUT_DIR"),
    "/canopy_app_web_bridge_bg.wasm.zst"
));

fn embedded_nsh_wasm() -> &'static [u8] {
    static DECOMPRESSED: OnceLock<Vec<u8>> = OnceLock::new();

    DECOMPRESSED
        .get_or_init(|| {
            zstd::stream::decode_all(EMBEDDED_NSH_WASM_ZST).expect("decompress embedded nsh.wasm")
        })
        .as_slice()
}

fn embedded_bridge_wasm() -> &'static [u8] {
    static DECOMPRESSED: OnceLock<Vec<u8>> = OnceLock::new();

    DECOMPRESSED
        .get_or_init(|| {
            zstd::stream::decode_all(EMBEDDED_BRIDGE_WASM_ZST)
                .expect("decompress embedded canopy_app_web_bridge_bg.wasm")
        })
        .as_slice()
}

fn compute_etag(bytes: &[u8]) -> HeaderValue {
    const FNV_OFFSET_BASIS: u128 = 0x6c62272e07bb014262b821756295c58d;
    const FNV_PRIME: u128 = 0x0000000001000000000000000000013b;

    let mut hash = FNV_OFFSET_BASIS;

    for &byte in bytes {
        hash ^= u128::from(byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }

    HeaderValue::from_str(&format!("\"{hash:032x}\"")).expect("valid ETag header value")
}

fn if_none_match_matches(headers: &HeaderMap, etag: &HeaderValue) -> bool {
    let Ok(expected) = etag.to_str() else {
        return false;
    };

    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .any(|candidate| {
            candidate == "*" || candidate.strip_prefix("W/").unwrap_or(candidate) == expected
        })
}

fn serve_revalidated_asset(
    headers: &HeaderMap,
    content_type: &'static str,
    etag: &HeaderValue,
    body: &'static [u8],
) -> Response {
    if if_none_match_matches(headers, etag) {
        return (
            StatusCode::NOT_MODIFIED,
            [
                (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
                (header::ETAG, etag.clone()),
            ],
        )
            .into_response();
    }

    (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(content_type)),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
            (header::ETAG, etag.clone()),
        ],
        body,
    )
        .into_response()
}

/// Builds the Axum router serving the embedded web shell `index.html` at `/`.
pub(crate) fn embedded_index_router() -> Router {
    Router::new()
        .route(
            "/",
            get(|| async {
                (
                    [
                        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                        (header::CACHE_CONTROL, "no-store"),
                    ],
                    EMBEDDED_INDEX_HTML,
                )
            }),
        )
        .layer(SetResponseHeaderLayer::appending(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("frame-ancestors 'none'"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("DENY"),
        ))
}

/// Builds the Axum router serving embedded web shell and NSH runtime assets.
pub(crate) fn embedded_router() -> Router {
    Router::new()
        .route(
            "/",
            get(|| async {
                (
                    [
                        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                        (header::CACHE_CONTROL, "no-store"),
                    ],
                    EMBEDDED_INDEX_HTML,
                )
            }),
        )
        .route(
            "/oauth/consent",
            get(|| async {
                (
                    [
                        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                        (header::CACHE_CONTROL, "no-store"),
                        (header::REFERRER_POLICY, "no-referrer"),
                    ],
                    EMBEDDED_INDEX_HTML,
                )
            }),
        )
        .route(
            "/nsh-web/shell.js",
            get(|| async {
                (
                    [
                        (
                            header::CONTENT_TYPE,
                            "application/javascript; charset=utf-8",
                        ),
                        (header::CACHE_CONTROL, "no-store"),
                    ],
                    canopy_host_nsh::SHELL_JS.as_bytes(),
                )
            }),
        )
        .route(
            "/nsh-web/nsh.js",
            get(|headers: HeaderMap| async move {
                static ETAG: OnceLock<HeaderValue> = OnceLock::new();
                let etag = ETAG.get_or_init(|| compute_etag(EMBEDDED_NSH_JS));

                serve_revalidated_asset(
                    &headers,
                    "application/javascript; charset=utf-8",
                    etag,
                    EMBEDDED_NSH_JS,
                )
            }),
        )
        .route(
            "/nsh-web/nsh.wasm",
            get(|headers: HeaderMap| async move {
                static ETAG: OnceLock<HeaderValue> = OnceLock::new();
                let etag = ETAG.get_or_init(|| compute_etag(EMBEDDED_NSH_WASM_ZST));

                serve_revalidated_asset(&headers, "application/wasm", etag, embedded_nsh_wasm())
            }),
        )
        .route(
            "/nsh-web/canopy_app_web_bridge.js",
            get(|headers: HeaderMap| async move {
                static ETAG: OnceLock<HeaderValue> = OnceLock::new();
                let etag = ETAG.get_or_init(|| compute_etag(EMBEDDED_BRIDGE_JS));

                serve_revalidated_asset(
                    &headers,
                    "application/javascript; charset=utf-8",
                    etag,
                    EMBEDDED_BRIDGE_JS,
                )
            }),
        )
        .route(
            "/nsh-web/canopy_app_web_bridge_bg.wasm",
            get(|headers: HeaderMap| async move {
                static ETAG: OnceLock<HeaderValue> = OnceLock::new();
                let etag = ETAG.get_or_init(|| compute_etag(EMBEDDED_BRIDGE_WASM_ZST));

                serve_revalidated_asset(&headers, "application/wasm", etag, embedded_bridge_wasm())
            }),
        )
        .route(
            "/nsh-web/{*rest}",
            get(|| async { StatusCode::NOT_FOUND.into_response() }),
        )
        .layer(SetResponseHeaderLayer::appending(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("frame-ancestors 'none'"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("DENY"),
        ))
}

/// Builds the Axum router serving the static web shell `index.html` at `/` from `web_dir`.
pub(crate) fn index_router(web_dir: impl Into<PathBuf>) -> Router {
    let dir = web_dir.into();
    let no_store = SetResponseHeaderLayer::overriding(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );

    let index_service = ServiceBuilder::new()
        .layer(no_store)
        .service(ServeFile::new(dir.join("index.html")));

    Router::new()
        .route_service("/", index_service)
        .layer(SetResponseHeaderLayer::appending(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("frame-ancestors 'none'"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("DENY"),
        ))
}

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

    let static_assets_service = ServiceBuilder::new()
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        ))
        .service(ServeDir::new(&dir));

    Router::new()
        .route_service("/nsh-web/shell.js", shell_js_service)
        .nest_service("/nsh-web", static_assets_service)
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

    #[tokio::test]
    async fn embedded_router_serves_shell_and_wasm_assets() {
        let app = embedded_router();

        for path in [
            "/",
            "/oauth/consent",
            "/nsh-web/shell.js",
            "/nsh-web/nsh.js",
            "/nsh-web/nsh.wasm",
            "/nsh-web/canopy_app_web_bridge.js",
            "/nsh-web/canopy_app_web_bridge_bg.wasm",
        ] {
            let res = app
                .clone()
                .oneshot(Request::get(path).body(Body::empty()).unwrap())
                .await
                .unwrap();

            assert_eq!(res.status(), StatusCode::OK, "expected 200 for {path}");
        }

        for path in [
            "/nsh-web/nsh.js",
            "/nsh-web/nsh.wasm",
            "/nsh-web/canopy_app_web_bridge.js",
            "/nsh-web/canopy_app_web_bridge_bg.wasm",
        ] {
            let res = app
                .clone()
                .oneshot(Request::get(path).body(Body::empty()).unwrap())
                .await
                .unwrap();

            assert_eq!(
                res.headers().get(header::CACHE_CONTROL).unwrap(),
                "no-cache"
            );

            let etag = res.headers().get(header::ETAG).unwrap().clone();

            let revalidated = app
                .clone()
                .oneshot(
                    Request::get(path)
                        .header(header::IF_NONE_MATCH, etag)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();

            assert_eq!(
                revalidated.status(),
                StatusCode::NOT_MODIFIED,
                "expected 304 for {path}",
            );
        }
    }
}
