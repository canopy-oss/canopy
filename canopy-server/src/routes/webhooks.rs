use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use axum_extra::extract::WithRejection;
use canopy_protocol::{
    PluginInstanceId, UserId, WebhookId,
    chrono::{DateTime, Utc},
    rpc::RpcCode,
};
use canopy_services::{
    rpc::IdempotencyKey,
    webhook::{
        CreateWebhook, IssuedWebhook, WebhookName, WebhookService, WebhookServiceError,
        WebhookSummary,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tower_http::set_header::SetResponseHeaderLayer;
use utoipa_axum::{router::OpenApiRouter, routes};

use super::{
    ApiError, ErrorResponse,
    extractors::{
        idempotency::{WebhookIdempotencyKey, extract_slack_event_id},
        session::{ApiAdminRead, ApiAdminWrite, ApiPrincipal},
        webhook::WebhookRequest,
    },
    no_store,
};

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct CreateWebhookRequest {
    name: String,
    #[schema(value_type = Uuid)]
    plugin_instance_id: PluginInstanceId,
    function: String,
    #[serde(default)]
    #[schema(nullable = false, value_type = Option<String>, format = DateTime)]
    expires_at: Option<DateTime<Utc>>,
}

impl TryFrom<CreateWebhookRequest> for CreateWebhook {
    type Error = ApiError;

    fn try_from(value: CreateWebhookRequest) -> Result<Self, Self::Error> {
        let name = WebhookName::try_from(value.name)
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "Invalid webhook name"))?;

        let function = value.function.trim().to_owned();

        if function.is_empty() {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "Invalid plugin function",
            ));
        }

        Ok(Self {
            name,
            plugin_instance_id: value.plugin_instance_id,
            function,
            expires_at: value.expires_at,
        })
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
struct WebhookResponse {
    #[schema(value_type = Uuid)]
    id: WebhookId,
    #[schema(value_type = Uuid)]
    plugin_instance_id: PluginInstanceId,
    function: String,
    name: String,
    token_prefix: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, value_type = Option<String>, format = DateTime)]
    expires_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, value_type = Option<String>, format = DateTime)]
    last_used_at: Option<DateTime<Utc>>,
    #[schema(value_type = String, format = DateTime)]
    created_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, value_type = Option<Uuid>)]
    created_by: Option<UserId>,
}

impl From<WebhookSummary> for WebhookResponse {
    fn from(value: WebhookSummary) -> Self {
        Self {
            id: value.id,
            plugin_instance_id: value.plugin_instance_id,
            function: value.function,
            name: value.name,
            token_prefix: value.token_prefix,
            expires_at: value.expires_at,
            last_used_at: value.last_used_at,
            created_at: value.created_at,
            created_by: value.created_by,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
struct WebhookListResponse {
    webhooks: Vec<WebhookResponse>,
}

impl From<Vec<WebhookSummary>> for WebhookListResponse {
    fn from(value: Vec<WebhookSummary>) -> Self {
        Self {
            webhooks: value.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
struct CreatedWebhookResponse {
    #[serde(flatten)]
    webhook: WebhookResponse,
    token: String,
    url: String,
}

impl From<IssuedWebhook> for CreatedWebhookResponse {
    fn from(value: IssuedWebhook) -> Self {
        Self {
            webhook: value.summary.clone().into(),
            token: value.token.as_str().to_owned(),
            url: value.url.clone(),
        }
    }
}

impl From<WebhookServiceError> for ApiError {
    fn from(error: WebhookServiceError) -> Self {
        match error {
            WebhookServiceError::Forbidden => {
                ApiError::new(StatusCode::FORBIDDEN, "Tenant management role required")
            }
            WebhookServiceError::InsufficientScope(_) => {
                ApiError::new(StatusCode::FORBIDDEN, "Insufficient scope")
            }
            WebhookServiceError::NotFound | WebhookServiceError::WebhookNotFound => {
                ApiError::new(StatusCode::NOT_FOUND, "Not found")
            }
            WebhookServiceError::InactiveServiceAccount => {
                ApiError::new(StatusCode::CONFLICT, "Service account is inactive")
            }
            WebhookServiceError::PluginInstanceNotFound => {
                ApiError::new(StatusCode::BAD_REQUEST, "Plugin instance not found")
            }
            WebhookServiceError::MissingServerModule => {
                ApiError::new(StatusCode::BAD_REQUEST, "Plugin has no server module")
            }
            WebhookServiceError::FunctionNotFound => {
                ApiError::new(StatusCode::BAD_REQUEST, "Plugin function not found")
            }
            WebhookServiceError::InvalidExpiration => ApiError::new(
                StatusCode::BAD_REQUEST,
                "Webhook expiration must be in the future",
            ),
            WebhookServiceError::PayloadTooLarge => {
                ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "RPC payload is too large")
            }
            WebhookServiceError::IdempotencyConflict => ApiError::new(
                StatusCode::CONFLICT,
                "A request with this idempotency key is already in progress",
            ),
            WebhookServiceError::IdempotencyKeyMismatch => ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Idempotency key was already used with a different request payload",
            ),
            WebhookServiceError::Timeout => {
                ApiError::new(StatusCode::GATEWAY_TIMEOUT, "Plugin execution timed out")
            }
            WebhookServiceError::PluginFault(error) => {
                tracing::error!(%error, "plugin execution failed during webhook management");

                ApiError::new(StatusCode::BAD_GATEWAY, "Plugin execution failed")
            }
            WebhookServiceError::PluginError(status) => {
                tracing::error!(%status, "plugin returned error during webhook management");

                ApiError::new(StatusCode::BAD_GATEWAY, "Plugin execution failed")
            }
            WebhookServiceError::Internal(error) => {
                tracing::error!(%error, "webhook management request failed");

                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
            }
        }
    }
}

/// Registers the authenticated service account webhook management endpoints.
pub fn router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Arc<WebhookService>: axum::extract::FromRef<S>,
{
    no_store(
        OpenApiRouter::default()
            .routes(routes!(
                list_service_account_webhooks,
                create_service_account_webhook,
            ))
            .routes(routes!(delete_service_account_webhook)),
    )
}

/// Registers the unauthenticated inbound webhook trigger endpoint.
pub fn trigger_router(webhooks: Arc<WebhookService>) -> Router {
    Router::new()
        .route("/webhooks/{token}", post(trigger_webhook))
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        ))
        .with_state(webhooks)
}

/// List inbound webhooks owned by a service account.
#[utoipa::path(
    get,
    path = "/api/service-accounts/{id}/webhooks",
    tag = "service-accounts",
    operation_id = "list_service_account_webhooks",
    params(("id" = Uuid, Path, description = "Service account identifier")),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Service account inbound webhooks", body = WebhookListResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn list_service_account_webhooks(
    principal: ApiPrincipal<ApiAdminRead>,
    State(service): State<Arc<WebhookService>>,
    WithRejection(Path(id), _): WithRejection<Path<UserId>, ApiError>,
) -> Result<Json<WebhookListResponse>, ApiError> {
    let webhooks = service
        .list_service_account_webhooks(&principal, id)
        .await?;

    Ok(Json(webhooks.into()))
}

/// Create an inbound webhook for a service account.
#[utoipa::path(
    post,
    path = "/api/service-accounts/{id}/webhooks",
    tag = "service-accounts",
    operation_id = "create_service_account_webhook",
    params(("id" = Uuid, Path, description = "Service account identifier")),
    request_body = CreateWebhookRequest,
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 201, description = "Created service account inbound webhook", body = CreatedWebhookResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 409, description = "Service account is inactive", body = ErrorResponse),
        (status = 413, description = "Body too large", body = ErrorResponse),
        (status = 415, description = "Expected JSON", body = ErrorResponse),
        (status = 422, description = "Invalid request fields", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
        (status = 502, description = "Plugin execution failed", body = ErrorResponse),
        (status = 504, description = "Plugin execution timed out", body = ErrorResponse),
    )
)]
async fn create_service_account_webhook(
    principal: ApiPrincipal<ApiAdminWrite>,
    State(service): State<Arc<WebhookService>>,
    WithRejection(Path(id), _): WithRejection<Path<UserId>, ApiError>,
    WithRejection(Json(request), _): WithRejection<Json<CreateWebhookRequest>, ApiError>,
) -> Result<(StatusCode, Json<CreatedWebhookResponse>), ApiError> {
    let created = service
        .create_service_account_webhook(&principal, id, request.try_into()?)
        .await?;

    Ok((StatusCode::CREATED, Json(created.into())))
}

/// Permanently delete an inbound webhook owned by a service account.
#[utoipa::path(
    delete,
    path = "/api/service-accounts/{id}/webhooks/{webhook_id}",
    tag = "service-accounts",
    operation_id = "delete_service_account_webhook",
    params(
        ("id" = Uuid, Path, description = "Service account identifier"),
        ("webhook_id" = Uuid, Path, description = "Webhook identifier"),
    ),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 204, description = "Webhook deleted"),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn delete_service_account_webhook(
    principal: ApiPrincipal<ApiAdminWrite>,
    State(service): State<Arc<WebhookService>>,
    WithRejection(Path((id, webhook_id)), _): WithRejection<Path<(UserId, WebhookId)>, ApiError>,
) -> Result<StatusCode, ApiError> {
    service
        .delete_service_account_webhook(&principal, id, webhook_id)
        .await?;

    Ok(StatusCode::NO_CONTENT)
}

async fn trigger_webhook(
    State(service): State<Arc<WebhookService>>,
    headers: HeaderMap,
    WebhookIdempotencyKey(idempotency_key): WebhookIdempotencyKey,
    request: WebhookRequest,
) -> Result<Json<Value>, TriggerHttpError> {
    let key = idempotency_key
        .or_else(|| extract_slack_event_id(&headers, &request.payload))
        .unwrap_or_else(IdempotencyKey::generate);

    let response = service.invoke(&request.token, request.payload, key).await?;

    Ok(Json(response))
}

struct TriggerHttpError(WebhookServiceError);

impl From<WebhookServiceError> for TriggerHttpError {
    fn from(value: WebhookServiceError) -> Self {
        Self(value)
    }
}

fn rpc_code_to_http_status(code: RpcCode) -> StatusCode {
    match code {
        RpcCode::InvalidArgument => StatusCode::BAD_REQUEST,
        RpcCode::PermissionDenied => StatusCode::FORBIDDEN,
        RpcCode::NotFound => StatusCode::NOT_FOUND,
        RpcCode::Conflict => StatusCode::CONFLICT,
        RpcCode::Unimplemented => StatusCode::NOT_IMPLEMENTED,
        RpcCode::Internal => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

impl IntoResponse for TriggerHttpError {
    fn into_response(self) -> Response {
        match self.0 {
            WebhookServiceError::WebhookNotFound => {
                ApiError::new(StatusCode::NOT_FOUND, "Webhook not found").into_response()
            }
            WebhookServiceError::MissingServerModule => {
                ApiError::new(StatusCode::BAD_REQUEST, "Plugin has no server module")
                    .into_response()
            }
            WebhookServiceError::PayloadTooLarge => {
                ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "RPC payload is too large")
                    .into_response()
            }
            WebhookServiceError::IdempotencyConflict => ApiError::new(
                StatusCode::CONFLICT,
                "A request with this idempotency key is already in progress",
            )
            .into_response(),
            WebhookServiceError::IdempotencyKeyMismatch => ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Idempotency key was already used with a different request payload",
            )
            .into_response(),
            WebhookServiceError::Timeout => {
                ApiError::new(StatusCode::GATEWAY_TIMEOUT, "Plugin execution timed out")
                    .into_response()
            }
            WebhookServiceError::PluginFault(error) => {
                tracing::error!(%error, "plugin webhook execution failed");

                ApiError::new(StatusCode::BAD_GATEWAY, "Plugin execution failed").into_response()
            }
            WebhookServiceError::PluginError(status) => {
                let code = rpc_code_to_http_status(status.code);

                let body = ErrorResponse {
                    code: code.as_u16(),
                    message: status.message,
                };

                let mut response = (code, Json(body)).into_response();

                response
                    .headers_mut()
                    .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

                response
            }
            error => {
                tracing::error!(%error, "inbound webhook invocation failed");

                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
                    .into_response()
            }
        }
    }
}

#[cfg(test)]
mod tests;
