//! Authenticated tenant group and service account management routes.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use axum_extra::extract::WithRejection;
use canopy_protocol::{
    ApiTokenId, GroupId, UserId,
    chrono::{DateTime, Utc},
};
use canopy_services::tenant::{
    CreateServiceAccount, NewUserGroup, ServiceAccount, ServiceAccountDescription,
    ServiceAccountName, ServiceAccountRole, TenantService, TenantServiceError,
    UpdateServiceAccount, UserGroup, UserStatus,
};
use serde::{Deserialize, Serialize};
use utoipa_axum::{router::OpenApiRouter, routes};

use super::{
    ApiError, ErrorResponse,
    extractors::session::{ApiAdminRead, ApiAdminWrite, ApiPrincipal},
    user::{ApiTokenListResponse, CreateApiTokenRequest, CreatedApiTokenResponse},
};

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub(super) struct TenantInfo {
    id: uuid::Uuid,
    slug: String,
}

impl From<canopy_services::tenant::TenantInfo> for TenantInfo {
    fn from(value: canopy_services::tenant::TenantInfo) -> Self {
        Self {
            id: value.id.into(),
            slug: value.slug.into(),
        }
    }
}

pub fn router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Arc<TenantService>: axum::extract::FromRef<S>,
{
    super::no_store(
        OpenApiRouter::default()
            .routes(routes!(list_groups, create_group))
            .routes(routes!(get_group, update_group, delete_group))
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

impl From<TenantServiceError> for ApiError {
    fn from(error: TenantServiceError) -> Self {
        match error {
            TenantServiceError::Forbidden => {
                Self::new(StatusCode::FORBIDDEN, "Tenant management role required")
            }
            TenantServiceError::InsufficientScope(_) => {
                Self::new(StatusCode::FORBIDDEN, "Insufficient scope")
            }
            TenantServiceError::NotFound
            | TenantServiceError::TokenNotFound
            | TenantServiceError::RootPluginNotFound(_) => {
                Self::new(StatusCode::NOT_FOUND, "Not found")
            }
            TenantServiceError::Conflict => {
                Self::new(StatusCode::CONFLICT, "Tenant update conflicted")
            }
            TenantServiceError::InactiveServiceAccount => {
                Self::new(StatusCode::CONFLICT, "Service account is inactive")
            }
            TenantServiceError::EmptyScopes => {
                Self::new(StatusCode::BAD_REQUEST, "At least one scope is required")
            }
            TenantServiceError::ForbiddenScope => Self::new(
                StatusCode::FORBIDDEN,
                "Requested scopes exceed service account role",
            ),
            TenantServiceError::InvalidExpiration => Self::new(
                StatusCode::BAD_REQUEST,
                "Token expiration must be in the future",
            ),
            TenantServiceError::Internal(error) => {
                tracing::error!(%error, "tenant request failed");

                Self::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
            }
        }
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct SaveGroupRequest {
    name: String,
    #[schema(value_type = Vec<Uuid>)]
    users: Vec<UserId>,
}

impl From<SaveGroupRequest> for NewUserGroup {
    fn from(value: SaveGroupRequest) -> Self {
        Self {
            name: value.name,
            users: value.users,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
struct GroupResponse {
    #[schema(value_type = Uuid)]
    id: GroupId,
    name: String,
    #[schema(value_type = Vec<Uuid>)]
    users: Vec<UserId>,
}

impl From<UserGroup> for GroupResponse {
    fn from(value: UserGroup) -> Self {
        Self {
            id: value.id,
            name: value.name,
            users: value.users,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
struct GroupListResponse {
    groups: Vec<GroupResponse>,
}

impl From<Vec<UserGroup>> for GroupListResponse {
    fn from(value: Vec<UserGroup>) -> Self {
        Self {
            groups: value.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ServiceAccountRoleWire {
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
pub(super) enum ServiceAccountStatusWire {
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

/// List tenant groups.
#[utoipa::path(
    get,
    path = "/api/groups",
    tag = "groups",
    operation_id = "list_groups",
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Tenant groups", body = GroupListResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn list_groups(
    principal: ApiPrincipal<ApiAdminRead>,
    State(service): State<Arc<TenantService>>,
) -> Result<Json<GroupListResponse>, ApiError> {
    let groups = service.list_groups(&principal).await?;

    Ok(Json(groups.into()))
}

/// Read a tenant group.
#[utoipa::path(
    get,
    path = "/api/groups/{id}",
    tag = "groups",
    operation_id = "get_group",
    params(("id" = Uuid, Path, description = "Group identifier")),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Tenant group", body = GroupResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn get_group(
    principal: ApiPrincipal<ApiAdminRead>,
    State(service): State<Arc<TenantService>>,
    WithRejection(Path(id), _): WithRejection<Path<GroupId>, ApiError>,
) -> Result<Json<GroupResponse>, ApiError> {
    let group = service.get_group(&principal, id).await?;

    Ok(Json(group.into()))
}

/// Create a tenant group.
#[utoipa::path(
    post,
    path = "/api/groups",
    tag = "groups",
    operation_id = "create_group",
    request_body = SaveGroupRequest,
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 201, description = "Tenant group", body = GroupResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 409, description = "Tenant update conflicted", body = ErrorResponse),
        (status = 413, description = "Body too large", body = ErrorResponse),
        (status = 415, description = "Expected JSON", body = ErrorResponse),
        (status = 422, description = "Invalid request fields", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn create_group(
    principal: ApiPrincipal<ApiAdminWrite>,
    State(service): State<Arc<TenantService>>,
    WithRejection(Json(group), _): WithRejection<Json<SaveGroupRequest>, ApiError>,
) -> Result<(StatusCode, Json<GroupResponse>), ApiError> {
    let created = service.create_group(&principal, group.into()).await?;

    Ok((StatusCode::CREATED, Json(created.into())))
}

/// Replace a tenant group.
#[utoipa::path(
    put,
    path = "/api/groups/{id}",
    tag = "groups",
    operation_id = "update_group",
    params(("id" = Uuid, Path, description = "Group identifier")),
    request_body = SaveGroupRequest,
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Tenant group", body = GroupResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 409, description = "Tenant update conflicted", body = ErrorResponse),
        (status = 413, description = "Body too large", body = ErrorResponse),
        (status = 415, description = "Expected JSON", body = ErrorResponse),
        (status = 422, description = "Invalid request fields", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn update_group(
    principal: ApiPrincipal<ApiAdminWrite>,
    State(service): State<Arc<TenantService>>,
    WithRejection(Path(id), _): WithRejection<Path<GroupId>, ApiError>,
    WithRejection(Json(group), _): WithRejection<Json<SaveGroupRequest>, ApiError>,
) -> Result<Json<GroupResponse>, ApiError> {
    let updated = service.update_group(&principal, id, group.into()).await?;

    Ok(Json(updated.into()))
}

/// Delete a tenant group.
#[utoipa::path(
    delete,
    path = "/api/groups/{id}",
    tag = "groups",
    operation_id = "delete_group",
    params(("id" = Uuid, Path, description = "Group identifier")),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 204, description = "Group deleted"),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 409, description = "Tenant update conflicted", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn delete_group(
    principal: ApiPrincipal<ApiAdminWrite>,
    State(service): State<Arc<TenantService>>,
    WithRejection(Path(id), _): WithRejection<Path<GroupId>, ApiError>,
) -> Result<StatusCode, ApiError> {
    service.delete_group(&principal, id).await?;

    Ok(StatusCode::NO_CONTENT)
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
    State(service): State<Arc<TenantService>>,
) -> Result<Json<ServiceAccountListResponse>, ApiError> {
    let accounts = service.list_service_accounts(&principal).await?;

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
    State(service): State<Arc<TenantService>>,
    WithRejection(Json(request), _): WithRejection<Json<CreateServiceAccountRequest>, ApiError>,
) -> Result<(StatusCode, Json<ServiceAccountResponse>), ApiError> {
    let created = service
        .create_service_account(&principal, request.try_into()?)
        .await?;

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
    State(service): State<Arc<TenantService>>,
    WithRejection(Path(id), _): WithRejection<Path<UserId>, ApiError>,
) -> Result<Json<ServiceAccountResponse>, ApiError> {
    let account = service.get_service_account(&principal, id).await?;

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
    State(service): State<Arc<TenantService>>,
    WithRejection(Path(id), _): WithRejection<Path<UserId>, ApiError>,
    WithRejection(Json(request), _): WithRejection<Json<UpdateServiceAccountRequest>, ApiError>,
) -> Result<Json<ServiceAccountResponse>, ApiError> {
    let updated = service
        .update_service_account(&principal, id, request.try_into()?)
        .await?;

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
    State(service): State<Arc<TenantService>>,
    WithRejection(Path(id), _): WithRejection<Path<UserId>, ApiError>,
) -> Result<StatusCode, ApiError> {
    service.delete_service_account(&principal, id).await?;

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
    State(service): State<Arc<TenantService>>,
    WithRejection(Path(id), _): WithRejection<Path<UserId>, ApiError>,
) -> Result<Json<ApiTokenListResponse>, ApiError> {
    let tokens = service.list_service_account_tokens(&principal, id).await?;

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
    State(service): State<Arc<TenantService>>,
    WithRejection(Path(id), _): WithRejection<Path<UserId>, ApiError>,
    WithRejection(Json(request), _): WithRejection<Json<CreateApiTokenRequest>, ApiError>,
) -> Result<(StatusCode, Json<CreatedApiTokenResponse>), ApiError> {
    let created = service
        .create_service_account_token(&principal, id, request.try_into()?)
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
    State(service): State<Arc<TenantService>>,
    WithRejection(Path((id, token_id)), _): WithRejection<Path<(UserId, ApiTokenId)>, ApiError>,
) -> Result<StatusCode, ApiError> {
    service
        .revoke_service_account_token(&principal, id, token_id)
        .await?;

    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests;
