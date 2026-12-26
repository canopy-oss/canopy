use std::{borrow::Cow, sync::Arc};

use axum::{
    Json,
    extract::{
        FromRef,
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use canopy_services::{
    acp::AcpService, health::HealthCheckService, live::LiveObjectService,
    plugins::PluginDataService, rpc::PluginService, tenant::TenantService, user::UserService,
    webhook::WebhookService,
};
use tower_http::set_header::SetResponseHeaderLayer;
use utoipa_axum::router::OpenApiRouter;

pub mod agents;
pub mod auth;
pub mod bootstrap;
pub mod events;
pub mod extractors;
pub mod health;
pub mod live;
pub mod oauth;
pub mod passkey;
pub mod plugin;
pub mod rpc;
pub mod tenant;
pub mod user;
pub mod webhooks;

#[derive(Clone, FromRef)]
pub(crate) struct ApiState {
    pub origins: extractors::origin::RequestOrigins,
    pub tenants: Arc<TenantService>,
    pub users: Arc<UserService>,
    pub health: Arc<HealthCheckService>,
    pub rpc: Arc<PluginService>,
    pub webhooks: Arc<WebhookService>,
    pub acp: Arc<AcpService>,
    pub live: Arc<LiveObjectService>,
    pub plugins: Arc<PluginDataService>,
}

pub(crate) fn api() -> OpenApiRouter<ApiState> {
    bootstrap::router()
        .with_state::<ApiState>(())
        .merge(user::router())
        .merge(health::router())
        .merge(tenant::router())
        .merge(webhooks::router())
        .merge(agents::router())
        .merge(auth::router())
        .merge(oauth::consent_router())
        .merge(rpc::router())
        .merge(plugin::api_router())
        .merge(live::api_router())
}

#[derive(Debug, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
struct ErrorResponse {
    code: u16,
    message: String,
}

#[derive(Debug)]
pub(crate) struct ApiError {
    status: StatusCode,
    message: Cow<'static, str>,
    www_authenticate: Option<String>,
}

impl ApiError {
    fn new(status: StatusCode, message: impl Into<Cow<'static, str>>) -> Self {
        Self {
            status,
            message: message.into(),
            www_authenticate: None,
        }
    }

    pub(crate) fn with_www_authenticate(mut self, challenge: String) -> Self {
        self.www_authenticate = Some(challenge);
        self
    }
}

impl From<QueryRejection> for ApiError {
    fn from(error: QueryRejection) -> Self {
        Self::new(error.status(), "Invalid query parameters")
    }
}

impl From<PathRejection> for ApiError {
    fn from(error: PathRejection) -> Self {
        Self::new(error.status(), "Invalid path parameters")
    }
}

impl From<JsonRejection> for ApiError {
    fn from(error: JsonRejection) -> Self {
        let message = match error.status() {
            StatusCode::PAYLOAD_TOO_LARGE => "Body too large",
            StatusCode::UNSUPPORTED_MEDIA_TYPE => "Expected JSON",
            StatusCode::UNPROCESSABLE_ENTITY => "Invalid request fields",
            _ => "Invalid JSON",
        };

        Self::new(error.status(), message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = ErrorResponse {
            code: self.status.as_u16(),
            message: self.message.into_owned(),
        };

        let mut response = (self.status, Json(body)).into_response();

        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

        if let Some(challenge) = self.www_authenticate
            && let Ok(value) = HeaderValue::from_str(&challenge)
        {
            response
                .headers_mut()
                .insert(header::WWW_AUTHENTICATE, value);
        } else if self.status == StatusCode::UNAUTHORIZED {
            response
                .headers_mut()
                .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }

        response
    }
}

fn no_store<S: Clone + Send + Sync + 'static>(router: OpenApiRouter<S>) -> OpenApiRouter<S> {
    router.layer(SetResponseHeaderLayer::overriding(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    ))
}
