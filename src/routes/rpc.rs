use dioxus::prelude::*;

/// Backend RPC entrypoint. Dispatch to backend services will replace this stub.
#[post("/api/rpc")]
pub async fn request(data: serde_json::Value) -> Result<serde_json::Value> {
    let _ = data;
    Ok(serde_json::json!({ "message": "request received" }))
}

#[cfg(all(test, feature = "server"))]
mod tests {
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use dioxus::server::{DioxusRouterExt, FullstackState};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    #[tokio::test]
    async fn rpc_endpoint_returns_stub_response_over_http() {
        let response = axum::Router::new()
            .register_server_functions()
            .with_state(FullstackState::headless())
            .oneshot(
                Request::post("/api/rpc")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"data":{"message":"hello from plugin"}}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let response: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(response, serde_json::json!({"message": "request received"}));
    }
}
