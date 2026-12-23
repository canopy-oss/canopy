use std::{collections::BTreeSet, sync::Arc};

use axum::{
    Json,
    body::Body,
    extract::{Path, State},
    http::{HeaderValue, StatusCode, header},
    response::Response,
};
use axum_extra::extract::WithRejection;
use canopy_protocol::{
    ApiTokenId, Scope, UserId,
    chrono::{DateTime, Utc},
};
use canopy_services::user::{
    ApiTokenName, ApiTokenSummary, CreateApiToken, IssuedApiToken, UserService, UserServiceError,
};
use futures_util::TryStreamExt;
use serde::{Deserialize, Serialize};
use utoipa_axum::{router::OpenApiRouter, routes};

use super::{
    ApiError, ErrorResponse,
    extractors::session::{ApiPrincipal, ApiRead, AuthenticatedSession},
    no_store,
};

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum UserKind {
    Human,
    ServiceAccount,
    Agent,
}

impl From<canopy_services::user::UserKind> for UserKind {
    fn from(value: canopy_services::user::UserKind) -> Self {
        match value {
            canopy_services::user::UserKind::Human => Self::Human,
            canopy_services::user::UserKind::ServiceAccount => Self::ServiceAccount,
            canopy_services::user::UserKind::Agent => Self::Agent,
        }
    }
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum UserRole {
    Member,
    Admin,
    Owner,
}

impl From<canopy_services::user::UserRole> for UserRole {
    fn from(value: canopy_services::user::UserRole) -> Self {
        match value {
            canopy_services::user::UserRole::Member => Self::Member,
            canopy_services::user::UserRole::Admin => Self::Admin,
            canopy_services::user::UserRole::Owner => Self::Owner,
        }
    }
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum UserStatus {
    Active,
    Inactive,
}

impl From<canopy_services::user::UserStatus> for UserStatus {
    fn from(value: canopy_services::user::UserStatus) -> Self {
        match value {
            canopy_services::user::UserStatus::Active => Self::Active,
            canopy_services::user::UserStatus::Inactive => Self::Inactive,
        }
    }
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub(super) struct UserProfile {
    user_id: uuid::Uuid,
    kind: UserKind,
    role: UserRole,
    status: UserStatus,
    display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    description: Option<String>,
}

impl From<canopy_services::user::UserProfile> for UserProfile {
    fn from(value: canopy_services::user::UserProfile) -> Self {
        Self {
            user_id: value.user_id.into(),
            kind: value.kind.into(),
            role: value.role.into(),
            status: value.status.into(),
            display_name: value.display_name,
            email: value.email,
            description: value.description,
        }
    }
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct BatchUsersRequest {
    pub user_ids: Vec<uuid::Uuid>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(super) struct UserListResponse {
    pub users: Vec<UserProfile>,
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
            token_info: value.summary.clone().into(),
            token: value.token.as_str().to_owned(),
        }
    }
}

#[allow(dead_code)]
#[derive(utoipa::ToSchema)]
#[schema(value_type = String, format = Binary)]
struct ProfilePhotoBody(Vec<u8>);

const PROFILE_PHOTO_CSP: &str = "sandbox; default-src 'none'; frame-ancestors 'none'";

pub fn router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Arc<UserService>: axum::extract::FromRef<S>,
{
    no_store(
        OpenApiRouter::default()
            .routes(routes!(me))
            .routes(routes!(get_user))
            .routes(routes!(get_user_photo))
            .routes(routes!(batch_users))
            .routes(routes!(list_personal_tokens, create_personal_token))
            .routes(routes!(revoke_personal_token)),
    )
}

/// Read the signed-in user profile.
#[utoipa::path(
    get,
    path = "/api/user/me",
    tag = "user",
    operation_id = "me",
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "User profile", body = UserProfile),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Access denied", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn me(
    principal: ApiPrincipal<ApiRead>,
    State(users): State<Arc<UserService>>,
) -> Result<Json<UserProfile>, ApiError> {
    let profile = users.get_profile(&principal).await?;

    Ok(Json(profile.into()))
}

/// Read a user profile by ID within the signed-in tenant.
#[utoipa::path(
    get,
    path = "/api/users/{id}",
    tag = "user",
    operation_id = "get_user",
    params(("id" = Uuid, Path, description = "User identifier")),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "User profile", body = UserProfile),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Access denied", body = ErrorResponse),
        (status = 404, description = "User not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn get_user(
    principal: ApiPrincipal<ApiRead>,
    State(users): State<Arc<UserService>>,
    WithRejection(Path(id), _): WithRejection<Path<UserId>, ApiError>,
) -> Result<Json<UserProfile>, ApiError> {
    let profile = users
        .get_user(&principal, id)
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "User not found"))?;

    Ok(Json(profile.into()))
}

/// Read a user profile photo by ID within the signed-in tenant.
#[utoipa::path(
    get,
    path = "/api/users/{id}/photo",
    tag = "user",
    operation_id = "get_user_photo",
    params(("id" = Uuid, Path, description = "User identifier")),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "User profile photo", body = inline(ProfilePhotoBody), content_type = "image/*"),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Access denied", body = ErrorResponse),
        (status = 404, description = "User profile photo not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn get_user_photo(
    principal: ApiPrincipal<ApiRead>,
    State(users): State<Arc<UserService>>,
    WithRejection(Path(id), _): WithRejection<Path<UserId>, ApiError>,
) -> Result<Response, ApiError> {
    let image = users
        .get_user_photo(&principal, id)
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "User profile photo not found"))?;

    let content_type = HeaderValue::from_str(&image.content_type).map_err(|error| {
        tracing::error!(%error, user_id = %id, "stored user profile photo has invalid content-type");

        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
    })?;

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::X_FRAME_OPTIONS, "DENY")
        .header(header::REFERRER_POLICY, "no-referrer")
        .header("cross-origin-resource-policy", "same-origin")
        .header(header::CONTENT_SECURITY_POLICY, PROFILE_PHOTO_CSP);

    if let Some(content_length) = image.content_length {
        builder = builder.header(header::CONTENT_LENGTH, content_length);
    }

    let body = image.body.inspect_err(move |error| {
        tracing::error!(%error, user_id = %id, "failed while streaming user profile photo");
    });

    builder.body(Body::from_stream(body)).map_err(|error| {
        tracing::error!(%error, user_id = %id, "failed to build user profile photo response");

        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
    })
}

/// Fetch user profiles by ID within the signed-in tenant.
#[utoipa::path(
    post,
    path = "/api/users/batch",
    tag = "user",
    operation_id = "batch_users",
    request_body = BatchUsersRequest,
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Matched user profiles", body = UserListResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Access denied", body = ErrorResponse),
        (status = 415, description = "Expected JSON", body = ErrorResponse),
        (status = 422, description = "Invalid request fields", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn batch_users(
    principal: ApiPrincipal<ApiRead>,
    State(users): State<Arc<UserService>>,
    WithRejection(Json(body), _): WithRejection<Json<BatchUsersRequest>, ApiError>,
) -> Result<Json<UserListResponse>, ApiError> {
    let ids: BTreeSet<UserId> = body.user_ids.into_iter().map(Into::into).collect();
    let profiles = users.get_users(&principal, &ids).await?;

    Ok(Json(UserListResponse {
        users: profiles.into_iter().map(Into::into).collect(),
    }))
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
    State(service): State<Arc<UserService>>,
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
    State(service): State<Arc<UserService>>,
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
    State(service): State<Arc<UserService>>,
    WithRejection(Path(id), _): WithRejection<Path<ApiTokenId>, ApiError>,
) -> Result<StatusCode, ApiError> {
    service
        .revoke_personal_token(&session.principal(), id)
        .await?;

    Ok(StatusCode::NO_CONTENT)
}

impl From<UserServiceError> for ApiError {
    fn from(error: UserServiceError) -> Self {
        match error {
            UserServiceError::NotFound => {
                Self::new(StatusCode::UNAUTHORIZED, "Authentication is required")
            }
            UserServiceError::InactiveUser => Self::new(StatusCode::FORBIDDEN, "User is inactive"),
            UserServiceError::SessionRequired => {
                Self::new(StatusCode::UNAUTHORIZED, "Interactive session required")
            }
            UserServiceError::EmptyScopes => {
                Self::new(StatusCode::BAD_REQUEST, "At least one scope is required")
            }
            UserServiceError::ForbiddenScope => Self::new(
                StatusCode::FORBIDDEN,
                "Requested scopes exceed account role",
            ),
            UserServiceError::InvalidExpiration => Self::new(
                StatusCode::BAD_REQUEST,
                "Token expiration must be in the future",
            ),
            UserServiceError::TokenNotFound => Self::new(StatusCode::NOT_FOUND, "Not found"),
            UserServiceError::BatchTooLarge => {
                Self::new(StatusCode::BAD_REQUEST, "Batch size exceeds maximum")
            }
            UserServiceError::InvalidImageMediaType => Self::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Unsupported image media type",
            ),
            UserServiceError::Internal(error) => {
                tracing::error!(%error, "user request failed");

                Self::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
            }
        }
    }
}

#[cfg(test)]
mod tests;
