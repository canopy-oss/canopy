//! Authenticated tenant group management routes.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use axum_extra::extract::WithRejection;
use canopy_protocol::{GroupId, UserId};
use canopy_services::tenant::{NewUserGroup, TenantService, TenantServiceError, UserGroup};
use serde::{Deserialize, Serialize};
use utoipa_axum::{router::OpenApiRouter, routes};

use super::{ApiError, ErrorResponse, extractors::session::AuthenticatedSession};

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
            .routes(routes!(get_group, update_group, delete_group)),
    )
}

impl From<TenantServiceError> for ApiError {
    fn from(error: TenantServiceError) -> Self {
        match error {
            TenantServiceError::Forbidden => {
                Self::new(StatusCode::FORBIDDEN, "Tenant management role required")
            }
            TenantServiceError::NotFound => Self::new(StatusCode::NOT_FOUND, "Not found"),
            TenantServiceError::Conflict => {
                Self::new(StatusCode::CONFLICT, "Tenant update conflicted")
            }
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
    session: AuthenticatedSession,
    State(service): State<Arc<TenantService>>,
) -> Result<Json<GroupListResponse>, ApiError> {
    let groups = service
        .list_groups(session.tenant_id(), session.user_id())
        .await?;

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
    session: AuthenticatedSession,
    State(service): State<Arc<TenantService>>,
    WithRejection(Path(id), _): WithRejection<Path<GroupId>, ApiError>,
) -> Result<Json<GroupResponse>, ApiError> {
    let group = service
        .get_group(session.tenant_id(), session.user_id(), id)
        .await?;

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
    session: AuthenticatedSession,
    State(service): State<Arc<TenantService>>,
    WithRejection(Json(group), _): WithRejection<Json<SaveGroupRequest>, ApiError>,
) -> Result<(StatusCode, Json<GroupResponse>), ApiError> {
    let created = service
        .create_group(session.tenant_id(), session.user_id(), group.into())
        .await?;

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
    session: AuthenticatedSession,
    State(service): State<Arc<TenantService>>,
    WithRejection(Path(id), _): WithRejection<Path<GroupId>, ApiError>,
    WithRejection(Json(group), _): WithRejection<Json<SaveGroupRequest>, ApiError>,
) -> Result<Json<GroupResponse>, ApiError> {
    let updated = service
        .update_group(session.tenant_id(), session.user_id(), id, group.into())
        .await?;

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
    session: AuthenticatedSession,
    State(service): State<Arc<TenantService>>,
    WithRejection(Path(id), _): WithRejection<Path<GroupId>, ApiError>,
) -> Result<StatusCode, ApiError> {
    service
        .delete_group(session.tenant_id(), session.user_id(), id)
        .await?;

    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests;
