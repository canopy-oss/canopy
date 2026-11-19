#[cfg(feature = "server")]
use {
    axum::{Json, Router, extract::State, routing::get},
    canopy_services::health::{Health, HealthCheckService},
    std::sync::Arc,
};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HealthResponse {
    pub status: String,
}

#[cfg(feature = "server")]
impl From<Health> for HealthResponse {
    fn from(health: Health) -> Self {
        Self {
            status: health.status,
        }
    }
}

#[cfg(feature = "server")]
pub fn router(service: Arc<HealthCheckService>) -> Router {
    Router::new()
        .route("/api/health", get(health))
        .with_state(service)
}

#[cfg(feature = "server")]
async fn health(State(service): State<Arc<HealthCheckService>>) -> Json<HealthResponse> {
    Json(service.check().into())
}

#[cfg(all(test, feature = "server"))]
mod tests {
    use axum::{
        body::Body,
        http::{Request, StatusCode, header},
    };
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use super::*;

    #[tokio::test]
    async fn health_endpoint_returns_ok() {
        let response = router(Arc::new(HealthCheckService))
            .oneshot(Request::get("/api/health").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");

        let body = response.into_body().collect().await.unwrap().to_bytes();

        assert_eq!(body.as_ref(), br#"{"status":"ok"}"#);
    }
}
