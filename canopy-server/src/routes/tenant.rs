//! Authenticated tenant group management routes.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use canopy_protocol::{GroupId, UserId};
use canopy_services::tenant::{NewUserGroup, TenantService, TenantServiceError, UserGroup};
use serde::{Deserialize, Serialize};
use tower_http::set_header::SetResponseHeaderLayer;

use super::extractors::session::AuthenticatedSession;

pub fn router(service: Arc<TenantService>) -> Router {
    Router::new()
        .route("/api/groups", get(list_groups).post(create_group))
        .route(
            "/api/groups/{id}",
            get(get_group).put(update_group).delete(delete_group),
        )
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        ))
        .with_state(service)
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveGroupRequest {
    name: String,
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

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct GroupResponse {
    id: GroupId,
    name: String,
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

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct GroupListResponse {
    groups: Vec<GroupResponse>,
}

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
