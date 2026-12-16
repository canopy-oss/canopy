//! Session-only personal access token management routes.

use std::{collections::BTreeSet, sync::Arc};

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use axum_extra::extract::WithRejection;
use canopy_protocol::{
    ApiTokenId, Scope, UserId,
    chrono::{DateTime, Utc},
};
use canopy_services::authn::api_token::{
    ApiTokenName, ApiTokenService, ApiTokenServiceError, ApiTokenSummary, CreateApiToken,
    IssuedApiToken,
};
use serde::{Deserialize, Serialize};
use utoipa_axum::{router::OpenApiRouter, routes};

use super::{ApiError, ErrorResponse, extractors::session::AuthenticatedSession};

pub fn router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Arc<ApiTokenService>: axum::extract::FromRef<S>,
{
    super::no_store(
        OpenApiRouter::default()
            .routes(routes!(list_personal_tokens, create_personal_token))
            .routes(routes!(revoke_personal_token)),
    )
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateApiTokenRequest {
    pub name: String,
    pub scopes: Vec<String>,
    #[serde(default)]
    #[schema(nullable = false, value_type = Option<String>, format = DateTime)]
    pub expires_at: Option<DateTime<Utc>>,
}

impl TryFrom<CreateApiTokenRequest> for CreateApiToken {
    type Error = ApiError;

    fn try_from(value: CreateApiTokenRequest) -> Result<Self, Self::Error> {
        let name = ApiTokenName::try_from(value.name)
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "Invalid token name"))?;

        let scopes = value
            .scopes
            .into_iter()
            .map(|scope| scope.parse::<Scope>())
            .collect::<Result<BTreeSet<_>, _>>()
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "Invalid scope"))?;

        Ok(Self {
            name,
            scopes,
            expires_at: value.expires_at,
        })
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub(super) struct ApiTokenResponse {
    #[schema(value_type = Uuid)]
    pub id: ApiTokenId,
    pub name: String,
    pub token_prefix: String,
    pub scopes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, value_type = Option<String>, format = DateTime)]
    pub expires_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, value_type = Option<String>, format = DateTime)]
    pub revoked_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, value_type = Option<String>, format = DateTime)]
    pub last_used_at: Option<DateTime<Utc>>,
    #[schema(value_type = String, format = DateTime)]
    pub created_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, value_type = Option<Uuid>)]
    pub created_by: Option<UserId>,
}

impl From<ApiTokenSummary> for ApiTokenResponse {
    fn from(value: ApiTokenSummary) -> Self {
        Self {
            id: value.id,
            name: value.name,
            token_prefix: value.token_prefix,
            scopes: value.scopes.into_iter().map(String::from).collect(),
            expires_at: value.expires_at,
            revoked_at: value.revoked_at,
            last_used_at: value.last_used_at,
            created_at: value.created_at,
            created_by: value.created_by,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub(super) struct ApiTokenListResponse {
    pub tokens: Vec<ApiTokenResponse>,
}

impl From<Vec<ApiTokenSummary>> for ApiTokenListResponse {
    fn from(value: Vec<ApiTokenSummary>) -> Self {
        Self {
            tokens: value.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub(super) struct CreatedApiTokenResponse {
    #[serde(flatten)]
    pub token_info: ApiTokenResponse,
    pub token: String,
}

impl From<IssuedApiToken> for CreatedApiTokenResponse {
    fn from(value: IssuedApiToken) -> Self {
        Self {
            token_info: value.summary.into(),
            token: value.token,
        }
    }
}

impl From<ApiTokenServiceError> for ApiError {
    fn from(error: ApiTokenServiceError) -> Self {
        match error {
            ApiTokenServiceError::SessionRequired => {
                Self::new(StatusCode::UNAUTHORIZED, "Interactive session required")
            }
            ApiTokenServiceError::AccountUnavailable => {
                Self::new(StatusCode::FORBIDDEN, "Account is not active")
            }
            ApiTokenServiceError::EmptyScopes => {
                Self::new(StatusCode::BAD_REQUEST, "At least one scope is required")
            }
            ApiTokenServiceError::ForbiddenScope => Self::new(
                StatusCode::FORBIDDEN,
                "Requested scopes exceed account role",
            ),
            ApiTokenServiceError::InvalidExpiration => Self::new(
                StatusCode::BAD_REQUEST,
                "Token expiration must be in the future",
            ),
            ApiTokenServiceError::NotFound => Self::new(StatusCode::NOT_FOUND, "Not found"),
            ApiTokenServiceError::Internal(error) => {
                tracing::error!(%error, "api token request failed");

                Self::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
            }
        }
    }
}

/// List personal access tokens for the signed-in user.
#[utoipa::path(
    get,
    path = "/api/user/me/tokens",
    tag = "user",
    operation_id = "list_personal_tokens",
    security(("session" = [])),
    responses(
        (status = 200, description = "Personal access tokens", body = ApiTokenListResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn list_personal_tokens(
    session: AuthenticatedSession,
    State(service): State<Arc<ApiTokenService>>,
) -> Result<Json<ApiTokenListResponse>, ApiError> {
    let tokens = service.list_personal_tokens(&session.principal()).await?;

    Ok(Json(tokens.into()))
}

/// Create a personal access token for the signed-in user.
#[utoipa::path(
    post,
    path = "/api/user/me/tokens",
    tag = "user",
    operation_id = "create_personal_token",
    request_body = CreateApiTokenRequest,
    security(("session" = [])),
    responses(
        (status = 201, description = "Created personal access token", body = CreatedApiTokenResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Access denied", body = ErrorResponse),
        (status = 413, description = "Body too large", body = ErrorResponse),
        (status = 415, description = "Expected JSON", body = ErrorResponse),
        (status = 422, description = "Invalid request fields", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn create_personal_token(
    session: AuthenticatedSession,
    State(service): State<Arc<ApiTokenService>>,
    WithRejection(Json(request), _): WithRejection<Json<CreateApiTokenRequest>, ApiError>,
) -> Result<(StatusCode, Json<CreatedApiTokenResponse>), ApiError> {
    let created = service
        .create_personal_token(&session.principal(), request.try_into()?)
        .await?;

    Ok((StatusCode::CREATED, Json(created.into())))
}

/// Revoke a personal access token for the signed-in user.
#[utoipa::path(
    delete,
    path = "/api/user/me/tokens/{id}",
    tag = "user",
    operation_id = "revoke_personal_token",
    params(("id" = Uuid, Path, description = "API token identifier")),
    security(("session" = [])),
    responses(
        (status = 204, description = "Token revoked"),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Access denied", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn revoke_personal_token(
    session: AuthenticatedSession,
    State(service): State<Arc<ApiTokenService>>,
    WithRejection(Path(id), _): WithRejection<Path<ApiTokenId>, ApiError>,
) -> Result<StatusCode, ApiError> {
    service
        .revoke_personal_token(&session.principal(), id)
        .await?;

    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests;
