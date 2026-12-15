use std::sync::Arc;

use axum::{Json, extract::State};
use canopy_services::health::{Health, HealthCheckService};
use utoipa_axum::{router::OpenApiRouter, routes};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct HealthResponse {
    pub status: String,
}

impl From<Health> for HealthResponse {
    fn from(health: Health) -> Self {
        Self {
            status: health.status,
        }
    }
}

pub fn router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Arc<HealthCheckService>: axum::extract::FromRef<S>,
{
    OpenApiRouter::default().routes(routes!(health))
}

/// Check server health.
#[utoipa::path(
    get,
    path = "/api/health",
    tag = "health",
    operation_id = "health",
    responses(
        (status = 200, description = "Server status", body = HealthResponse),
    )
)]
async fn health(State(service): State<Arc<HealthCheckService>>) -> Json<HealthResponse> {
    Json(service.check().into())
}

#[cfg(test)]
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
        let response = axum::Router::from(router().with_state(Arc::new(HealthCheckService)))
            .oneshot(Request::get("/api/health").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");

        let body = response.into_body().collect().await.unwrap().to_bytes();

        assert_eq!(body.as_ref(), br#"{"status":"ok"}"#);
    }
}
