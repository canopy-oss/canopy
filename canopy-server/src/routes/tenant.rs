//! Authenticated tenant group management routes.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use canopy_protocol::{GroupId, UserId, api::ErrorResponse};
use canopy_services::tenant::{NewUserGroup, TenantService, TenantServiceError, UserGroup};
use serde::{Deserialize, Serialize};
use utoipa_axum::{router::OpenApiRouter, routes};

use super::extractors::session::AuthenticatedSession;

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

struct TenantHttpError(TenantServiceError);

impl From<TenantServiceError> for TenantHttpError {
    fn from(value: TenantServiceError) -> Self {
        Self(value)
    }
}

impl IntoResponse for TenantHttpError {
    fn into_response(self) -> Response {
        match self.0 {
            TenantServiceError::Forbidden => {
                (StatusCode::FORBIDDEN, "Tenant management role required").into_response()
            }
            TenantServiceError::NotFound => (StatusCode::NOT_FOUND, "Not found").into_response(),
            TenantServiceError::Conflict => {
                (StatusCode::CONFLICT, "Tenant update conflicted").into_response()
            }
            TenantServiceError::Internal(error) => {
                tracing::error!(%error, "tenant request failed");

                (StatusCode::INTERNAL_SERVER_ERROR, "Internal server error").into_response()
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
        (status = 403, description = "Tenant management role required", body = String, content_type = "text/plain"),
        (status = 500, description = "Internal server error", body = String, content_type = "text/plain"),
    )
)]
async fn list_groups(
    session: AuthenticatedSession,
    State(service): State<Arc<TenantService>>,
) -> Result<Json<GroupListResponse>, TenantHttpError> {
    let groups = service
        .list_groups(session.tenant_id(), session.user_id())
        .await?;

    Ok(Json(GroupListResponse {
        groups: groups.into_iter().map(Into::into).collect(),
    }))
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
        (status = 400, description = "Invalid request", body = String, content_type = "text/plain"),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = String, content_type = "text/plain"),
        (status = 404, description = "Not found", body = String, content_type = "text/plain"),
        (status = 500, description = "Internal server error", body = String, content_type = "text/plain"),
    )
)]
async fn get_group(
    session: AuthenticatedSession,
    State(service): State<Arc<TenantService>>,
    Path(id): Path<GroupId>,
) -> Result<Json<GroupResponse>, TenantHttpError> {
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
        (status = 400, description = "Invalid request", body = String, content_type = "text/plain"),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = String, content_type = "text/plain"),
        (status = 404, description = "Not found", body = String, content_type = "text/plain"),
        (status = 409, description = "Tenant update conflicted", body = String, content_type = "text/plain"),
        (status = 413, description = "Body too large", body = String, content_type = "text/plain"),
        (status = 415, description = "Expected JSON", body = String, content_type = "text/plain"),
        (status = 422, description = "Invalid request fields", body = String, content_type = "text/plain"),
        (status = 500, description = "Internal server error", body = String, content_type = "text/plain"),
    )
)]
async fn create_group(
    session: AuthenticatedSession,
    State(service): State<Arc<TenantService>>,
    Json(group): Json<SaveGroupRequest>,
) -> Result<(StatusCode, Json<GroupResponse>), TenantHttpError> {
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
        (status = 400, description = "Invalid request", body = String, content_type = "text/plain"),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = String, content_type = "text/plain"),
        (status = 404, description = "Not found", body = String, content_type = "text/plain"),
        (status = 409, description = "Tenant update conflicted", body = String, content_type = "text/plain"),
        (status = 413, description = "Body too large", body = String, content_type = "text/plain"),
        (status = 415, description = "Expected JSON", body = String, content_type = "text/plain"),
        (status = 422, description = "Invalid request fields", body = String, content_type = "text/plain"),
        (status = 500, description = "Internal server error", body = String, content_type = "text/plain"),
    )
)]
async fn update_group(
    session: AuthenticatedSession,
    State(service): State<Arc<TenantService>>,
    Path(id): Path<GroupId>,
    Json(group): Json<SaveGroupRequest>,
) -> Result<Json<GroupResponse>, TenantHttpError> {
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
        (status = 400, description = "Invalid request", body = String, content_type = "text/plain"),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = String, content_type = "text/plain"),
        (status = 404, description = "Not found", body = String, content_type = "text/plain"),
        (status = 409, description = "Tenant update conflicted", body = String, content_type = "text/plain"),
        (status = 500, description = "Internal server error", body = String, content_type = "text/plain"),
    )
)]
async fn delete_group(
    session: AuthenticatedSession,
    State(service): State<Arc<TenantService>>,
    Path(id): Path<GroupId>,
) -> Result<StatusCode, TenantHttpError> {
    service
        .delete_group(session.tenant_id(), session.user_id(), id)
        .await?;

    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests;
