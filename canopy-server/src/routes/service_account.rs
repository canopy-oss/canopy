//! Authenticated tenant service account and token management routes.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use axum_extra::extract::WithRejection;
use canopy_protocol::{
    ApiTokenId, UserId,
    chrono::{DateTime, Utc},
};
use canopy_services::service_account::{
    CreateServiceAccount, ServiceAccount, ServiceAccountDescription, ServiceAccountName,
    ServiceAccountRole, ServiceAccountService, ServiceAccountServiceError, UpdateServiceAccount,
    UserStatus,
};
use serde::{Deserialize, Serialize};
use utoipa_axum::{router::OpenApiRouter, routes};

use super::{
    ApiError, ErrorResponse,
    api_token::{ApiTokenListResponse, CreateApiTokenRequest, CreatedApiTokenResponse},
    extractors::session::{ApiAdminRead, ApiAdminWrite, ApiPrincipal},
};

pub fn router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Arc<ServiceAccountService>: axum::extract::FromRef<S>,
{
    super::no_store(
        OpenApiRouter::default()
            .routes(routes!(list_service_accounts, create_service_account))
            .routes(routes!(
                get_service_account,
                update_service_account,
                delete_service_account
            ))
            .routes(routes!(
                list_service_account_tokens,
                create_service_account_token
            ))
            .routes(routes!(revoke_service_account_token)),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
enum ServiceAccountRoleWire {
    Member,
    Admin,
}

impl From<ServiceAccountRoleWire> for ServiceAccountRole {
    fn from(value: ServiceAccountRoleWire) -> Self {
        match value {
            ServiceAccountRoleWire::Member => Self::Member,
            ServiceAccountRoleWire::Admin => Self::Admin,
        }
    }
}

impl From<ServiceAccountRole> for ServiceAccountRoleWire {
    fn from(value: ServiceAccountRole) -> Self {
        match value {
            ServiceAccountRole::Member => Self::Member,
            ServiceAccountRole::Admin => Self::Admin,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
enum ServiceAccountStatusWire {
    Active,
    Inactive,
}

impl From<ServiceAccountStatusWire> for UserStatus {
    fn from(value: ServiceAccountStatusWire) -> Self {
        match value {
            ServiceAccountStatusWire::Active => Self::Active,
            ServiceAccountStatusWire::Inactive => Self::Inactive,
        }
    }
}

impl From<UserStatus> for ServiceAccountStatusWire {
    fn from(value: UserStatus) -> Self {
        match value {
            UserStatus::Active => Self::Active,
            UserStatus::Inactive => Self::Inactive,
        }
    }
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct CreateServiceAccountRequest {
    display_name: String,
    #[serde(default)]
    #[schema(nullable = false)]
    description: Option<String>,
    role: ServiceAccountRoleWire,
}

impl TryFrom<CreateServiceAccountRequest> for CreateServiceAccount {
    type Error = ApiError;

    fn try_from(value: CreateServiceAccountRequest) -> Result<Self, Self::Error> {
        let display_name = ServiceAccountName::try_from(value.display_name)
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "Invalid service account name"))?;

        let description = value
            .description
            .map(ServiceAccountDescription::try_from)
            .transpose()
            .map_err(|_| {
                ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "Invalid service account description",
                )
            })?;

        Ok(Self {
            display_name,
            description,
            role: value.role.into(),
        })
    }
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct UpdateServiceAccountRequest {
    #[serde(default)]
    #[schema(nullable = false)]
    display_name: Option<String>,
    #[serde(default)]
    #[schema(nullable = false)]
    description: Option<String>,
    #[serde(default)]
    clear_description: bool,
    #[serde(default)]
    #[schema(nullable = false)]
    role: Option<ServiceAccountRoleWire>,
    #[serde(default)]
    #[schema(nullable = false)]
    status: Option<ServiceAccountStatusWire>,
}

impl TryFrom<UpdateServiceAccountRequest> for UpdateServiceAccount {
    type Error = ApiError;

    fn try_from(value: UpdateServiceAccountRequest) -> Result<Self, Self::Error> {
        if value.clear_description && value.description.is_some() {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "Cannot set both description and clear_description",
            ));
        }

        let display_name = value
            .display_name
            .map(ServiceAccountName::try_from)
            .transpose()
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "Invalid service account name"))?;

        let description = if value.clear_description {
            Some(None)
        } else {
            value
                .description
                .map(ServiceAccountDescription::try_from)
                .transpose()
                .map_err(|_| {
                    ApiError::new(
                        StatusCode::BAD_REQUEST,
                        "Invalid service account description",
                    )
                })?
                .map(Some)
        };

        Ok(Self {
            display_name,
            description,
            role: value.role.map(Into::into),
            status: value.status.map(Into::into),
        })
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
struct ServiceAccountResponse {
    #[schema(value_type = Uuid)]
    id: UserId,
    display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    description: Option<String>,
    role: ServiceAccountRoleWire,
    status: ServiceAccountStatusWire,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, value_type = Option<Uuid>)]
    created_by: Option<UserId>,
    #[schema(value_type = String, format = DateTime)]
    created_at: DateTime<Utc>,
}

impl From<ServiceAccount> for ServiceAccountResponse {
    fn from(value: ServiceAccount) -> Self {
        Self {
            id: value.id,
            display_name: value.display_name,
            description: value.description,
            role: value.role.into(),
            status: value.status.into(),
            created_by: value.created_by,
            created_at: value.created_at,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
struct ServiceAccountListResponse {
    service_accounts: Vec<ServiceAccountResponse>,
}

impl From<Vec<ServiceAccount>> for ServiceAccountListResponse {
    fn from(value: Vec<ServiceAccount>) -> Self {
        Self {
            service_accounts: value.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<ServiceAccountServiceError> for ApiError {
    fn from(error: ServiceAccountServiceError) -> Self {
        match error {
            ServiceAccountServiceError::Forbidden => {
                Self::new(StatusCode::FORBIDDEN, "Tenant management role required")
            }
            ServiceAccountServiceError::InsufficientScope(_) => {
                Self::new(StatusCode::FORBIDDEN, "Insufficient scope")
            }
            ServiceAccountServiceError::NotFound | ServiceAccountServiceError::TokenNotFound => {
                Self::new(StatusCode::NOT_FOUND, "Not found")
            }
            ServiceAccountServiceError::InactiveServiceAccount => {
                Self::new(StatusCode::CONFLICT, "Service account is inactive")
            }
            ServiceAccountServiceError::EmptyScopes => {
                Self::new(StatusCode::BAD_REQUEST, "At least one scope is required")
            }
            ServiceAccountServiceError::ForbiddenScope => Self::new(
                StatusCode::FORBIDDEN,
                "Requested scopes exceed service account role",
            ),
            ServiceAccountServiceError::InvalidExpiration => Self::new(
                StatusCode::BAD_REQUEST,
                "Token expiration must be in the future",
            ),
            ServiceAccountServiceError::Internal(error) => {
                tracing::error!(%error, "service account request failed");

                Self::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
            }
        }
    }
}

/// List tenant service accounts.
#[utoipa::path(
    get,
    path = "/api/service-accounts",
    tag = "service-accounts",
    operation_id = "list_service_accounts",
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Tenant service accounts", body = ServiceAccountListResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn list_service_accounts(
    principal: ApiPrincipal<ApiAdminRead>,
    State(service): State<Arc<ServiceAccountService>>,
) -> Result<Json<ServiceAccountListResponse>, ApiError> {
    let accounts = service.list(&principal).await?;

    Ok(Json(accounts.into()))
}

/// Create a tenant service account.
#[utoipa::path(
    post,
    path = "/api/service-accounts",
    tag = "service-accounts",
    operation_id = "create_service_account",
    request_body = CreateServiceAccountRequest,
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 201, description = "Created service account", body = ServiceAccountResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 413, description = "Body too large", body = ErrorResponse),
        (status = 415, description = "Expected JSON", body = ErrorResponse),
        (status = 422, description = "Invalid request fields", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn create_service_account(
    principal: ApiPrincipal<ApiAdminWrite>,
    State(service): State<Arc<ServiceAccountService>>,
    WithRejection(Json(request), _): WithRejection<Json<CreateServiceAccountRequest>, ApiError>,
) -> Result<(StatusCode, Json<ServiceAccountResponse>), ApiError> {
    let created = service.create(&principal, request.try_into()?).await?;

    Ok((StatusCode::CREATED, Json(created.into())))
}

/// Read a tenant service account.
#[utoipa::path(
    get,
    path = "/api/service-accounts/{id}",
    tag = "service-accounts",
    operation_id = "get_service_account",
    params(("id" = Uuid, Path, description = "Service account identifier")),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Tenant service account", body = ServiceAccountResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn get_service_account(
    principal: ApiPrincipal<ApiAdminRead>,
    State(service): State<Arc<ServiceAccountService>>,
    WithRejection(Path(id), _): WithRejection<Path<UserId>, ApiError>,
) -> Result<Json<ServiceAccountResponse>, ApiError> {
    let account = service.get(&principal, id).await?;

    Ok(Json(account.into()))
}

/// Update a tenant service account.
#[utoipa::path(
    patch,
    path = "/api/service-accounts/{id}",
    tag = "service-accounts",
    operation_id = "update_service_account",
    params(("id" = Uuid, Path, description = "Service account identifier")),
    request_body = UpdateServiceAccountRequest,
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Updated service account", body = ServiceAccountResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 413, description = "Body too large", body = ErrorResponse),
        (status = 415, description = "Expected JSON", body = ErrorResponse),
        (status = 422, description = "Invalid request fields", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn update_service_account(
    principal: ApiPrincipal<ApiAdminWrite>,
    State(service): State<Arc<ServiceAccountService>>,
    WithRejection(Path(id), _): WithRejection<Path<UserId>, ApiError>,
    WithRejection(Json(request), _): WithRejection<Json<UpdateServiceAccountRequest>, ApiError>,
) -> Result<Json<ServiceAccountResponse>, ApiError> {
    let updated = service.update(&principal, id, request.try_into()?).await?;

    Ok(Json(updated.into()))
}

/// Delete a tenant service account.
#[utoipa::path(
    delete,
    path = "/api/service-accounts/{id}",
    tag = "service-accounts",
    operation_id = "delete_service_account",
    params(("id" = Uuid, Path, description = "Service account identifier")),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 204, description = "Service account deleted"),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn delete_service_account(
    principal: ApiPrincipal<ApiAdminWrite>,
    State(service): State<Arc<ServiceAccountService>>,
    WithRejection(Path(id), _): WithRejection<Path<UserId>, ApiError>,
) -> Result<StatusCode, ApiError> {
    service.delete(&principal, id).await?;

    Ok(StatusCode::NO_CONTENT)
}

/// List API tokens issued for a service account.
#[utoipa::path(
    get,
    path = "/api/service-accounts/{id}/tokens",
    tag = "service-accounts",
    operation_id = "list_service_account_tokens",
    params(("id" = Uuid, Path, description = "Service account identifier")),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Service account API tokens", body = ApiTokenListResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn list_service_account_tokens(
    principal: ApiPrincipal<ApiAdminRead>,
    State(service): State<Arc<ServiceAccountService>>,
    WithRejection(Path(id), _): WithRejection<Path<UserId>, ApiError>,
) -> Result<Json<ApiTokenListResponse>, ApiError> {
    let tokens = service.list_tokens(&principal, id).await?;

    Ok(Json(tokens.into()))
}

/// Create an API token for a service account.
#[utoipa::path(
    post,
    path = "/api/service-accounts/{id}/tokens",
    tag = "service-accounts",
    operation_id = "create_service_account_token",
    params(("id" = Uuid, Path, description = "Service account identifier")),
    request_body = CreateApiTokenRequest,
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 201, description = "Created service account API token", body = CreatedApiTokenResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 409, description = "Service account is inactive", body = ErrorResponse),
        (status = 413, description = "Body too large", body = ErrorResponse),
        (status = 415, description = "Expected JSON", body = ErrorResponse),
        (status = 422, description = "Invalid request fields", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn create_service_account_token(
    principal: ApiPrincipal<ApiAdminWrite>,
    State(service): State<Arc<ServiceAccountService>>,
    WithRejection(Path(id), _): WithRejection<Path<UserId>, ApiError>,
    WithRejection(Json(request), _): WithRejection<Json<CreateApiTokenRequest>, ApiError>,
) -> Result<(StatusCode, Json<CreatedApiTokenResponse>), ApiError> {
    let created = service
        .create_token(&principal, id, request.try_into()?)
        .await?;

    Ok((StatusCode::CREATED, Json(created.into())))
}

/// Revoke an API token issued for a service account.
#[utoipa::path(
    delete,
    path = "/api/service-accounts/{id}/tokens/{token_id}",
    tag = "service-accounts",
    operation_id = "revoke_service_account_token",
    params(
        ("id" = Uuid, Path, description = "Service account identifier"),
        ("token_id" = Uuid, Path, description = "API token identifier"),
    ),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 204, description = "Token revoked"),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn revoke_service_account_token(
    principal: ApiPrincipal<ApiAdminWrite>,
    State(service): State<Arc<ServiceAccountService>>,
    WithRejection(Path((id, token_id)), _): WithRejection<Path<(UserId, ApiTokenId)>, ApiError>,
) -> Result<StatusCode, ApiError> {
    service.revoke_token(&principal, id, token_id).await?;

    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests;
