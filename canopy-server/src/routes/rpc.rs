use std::{collections::BTreeMap, num::NonZeroU16, sync::Arc};

use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use axum_extra::extract::WithRejection;
use canopy_protocol::{
    PluginInstanceId,
    rpc::{PluginStatus, RpcRequest},
};
use canopy_services::rpc::{
    InstanceUserCursor, InstanceUserProfilePage, InstanceUserQuery, PluginService,
    PluginServiceError, UserKind,
};
use serde::{Deserialize, Serialize};
use serde_json::{Number as SerdeNumber, Value};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use super::{
    ApiError, ErrorResponse,
    extractors::{
        idempotency::RequiredIdempotencyKey,
        session::{ApiPrincipal, ApiRead, ApiWrite},
    },
    user::UserProfile,
};

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(super) struct PluginInstance {
    instance_id: Uuid,
    name: String,
    version: String,
}

impl From<canopy_services::rpc::PluginDescription> for PluginInstance {
    fn from(value: canopy_services::rpc::PluginDescription) -> Self {
        Self {
            instance_id: value.instance_id.into(),
            name: value.name.to_string(),
            version: value.version.to_string(),
        }
    }
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
struct DescribedPluginInstance {
    plugin: PluginInstance,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    description: Option<String>,
    methods: Vec<MethodDescriptor>,
}

impl From<canopy_services::rpc::DescribedPluginInstance> for DescribedPluginInstance {
    fn from(value: canopy_services::rpc::DescribedPluginInstance) -> Self {
        Self {
            plugin: value.plugin.into(),
            description: value.manifest.description.clone(),
            methods: value
                .manifest
                .methods
                .iter()
                .cloned()
                .map(Into::into)
                .collect(),
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, utoipa::ToSchema)]
#[schema(value_type = String, min_length = 1, max_length = 255, pattern = "^[!-~]+$")]
pub(crate) struct IdempotencyKey(String);

#[derive(Debug, Serialize, utoipa::ToSchema)]
struct MethodDescriptor {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    description: Option<String>,
    input_schema: ParameterSchema,
}

impl From<canopy_protocol::rpc::MethodDescriptor> for MethodDescriptor {
    fn from(value: canopy_protocol::rpc::MethodDescriptor) -> Self {
        Self {
            name: value.name,
            description: value.description,
            input_schema: value.input_schema.into(),
        }
    }
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
struct ParameterSchema {
    #[serde(rename = "type")]
    schema_type: SchemaType,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    minimum: Option<JsonNumber>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    maximum: Option<JsonNumber>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, no_recursion)]
    items: Option<Box<ParameterSchema>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schema(no_recursion)]
    properties: BTreeMap<String, ParameterSchema>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    required: Vec<String>,
    #[serde(
        rename = "additionalProperties",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    additional_properties: Option<AdditionalProperties>,
    #[serde(default, rename = "enum", skip_serializing_if = "Vec::is_empty")]
    enum_values: Vec<String>,
    #[serde(default, rename = "oneOf", skip_serializing_if = "Vec::is_empty")]
    one_of: Vec<EnumVariantSchema>,
}

impl From<canopy_protocol::rpc::ParameterSchema> for ParameterSchema {
    fn from(value: canopy_protocol::rpc::ParameterSchema) -> Self {
        Self {
            schema_type: value.schema_type.into(),
            description: value.description,
            format: value.format,
            minimum: value.minimum.map(JsonNumber),
            maximum: value.maximum.map(JsonNumber),
            items: value.items.map(|schema| Box::new((*schema).into())),
            properties: value
                .properties
                .into_iter()
                .map(|(key, schema)| (key, schema.into()))
                .collect(),
            required: value.required,
            additional_properties: value.additional_properties.map(Into::into),
            enum_values: value.enum_values,
            one_of: value.one_of.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(transparent)]
struct JsonNumber(SerdeNumber);

impl utoipa::PartialSchema for JsonNumber {
    fn schema() -> utoipa::openapi::RefOr<utoipa::openapi::schema::Schema> {
        utoipa::openapi::ObjectBuilder::new()
            .schema_type(utoipa::openapi::schema::Type::Number)
            .build()
            .into()
    }
}

impl utoipa::ToSchema for JsonNumber {}

#[derive(Debug, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
enum SchemaType {
    String,
    Integer,
    Number,
    Boolean,
    Array,
    Object,
}

impl From<canopy_protocol::rpc::SchemaType> for SchemaType {
    fn from(value: canopy_protocol::rpc::SchemaType) -> Self {
        match value {
            canopy_protocol::rpc::SchemaType::String => Self::String,
            canopy_protocol::rpc::SchemaType::Integer => Self::Integer,
            canopy_protocol::rpc::SchemaType::Number => Self::Number,
            canopy_protocol::rpc::SchemaType::Boolean => Self::Boolean,
            canopy_protocol::rpc::SchemaType::Array => Self::Array,
            canopy_protocol::rpc::SchemaType::Object => Self::Object,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
enum AdditionalProperties {
    Bool(bool),
    Schema(Box<ParameterSchema>),
}

impl utoipa::PartialSchema for AdditionalProperties {
    fn schema() -> utoipa::openapi::RefOr<utoipa::openapi::schema::Schema> {
        let one_of = utoipa::openapi::OneOfBuilder::new()
            .item(
                utoipa::openapi::ObjectBuilder::new()
                    .schema_type(utoipa::openapi::schema::Type::Boolean),
            )
            .item(utoipa::openapi::Ref::from_schema_name("ParameterSchema"))
            .build();

        utoipa::openapi::schema::Schema::OneOf(one_of).into()
    }
}

impl utoipa::ToSchema for AdditionalProperties {}

impl From<canopy_protocol::rpc::AdditionalProperties> for AdditionalProperties {
    fn from(value: canopy_protocol::rpc::AdditionalProperties) -> Self {
        match value {
            canopy_protocol::rpc::AdditionalProperties::Bool(value) => Self::Bool(value),
            canopy_protocol::rpc::AdditionalProperties::Schema(value) => {
                Self::Schema(Box::new((*value).into()))
            }
        }
    }
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
struct EnumVariantSchema {
    #[serde(rename = "const")]
    value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    description: Option<String>,
}

impl From<canopy_protocol::rpc::EnumVariantSchema> for EnumVariantSchema {
    fn from(value: canopy_protocol::rpc::EnumVariantSchema) -> Self {
        Self {
            value: value.value,
            description: value.description,
        }
    }
}

/// Envelope returned for every completed plugin RPC invocation.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
enum RpcResponse {
    Ok { data: Value },
    Error { error: PluginStatus },
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
struct InstanceUserCursorResponse {
    display_name: String,
    id: Uuid,
}

impl From<InstanceUserCursor> for InstanceUserCursorResponse {
    fn from(value: InstanceUserCursor) -> Self {
        Self {
            display_name: value.display_name,
            id: value.id.into(),
        }
    }
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
struct InstanceUserPageResponse {
    users: Vec<UserProfile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    next: Option<InstanceUserCursorResponse>,
}

impl From<InstanceUserProfilePage> for InstanceUserPageResponse {
    fn from(value: InstanceUserProfilePage) -> Self {
        Self {
            users: value.users.into_iter().map(Into::into).collect(),
            next: value.next.map(Into::into),
        }
    }
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct ListInstanceUsersParams {
    /// Case-insensitive substring filter matching display name or email.
    q: Option<String>,
    /// Comma-separated account kinds to include (`human`, `service_account`, `agent`).
    kinds: Option<String>,
    /// Whether to include inactive accounts in results.
    include_inactive: Option<bool>,
    /// Cursor display name from the previous page.
    after_display_name: Option<String>,
    /// Cursor user ID from the previous page.
    after_id: Option<Uuid>,
    /// Maximum number of users to return (default 50).
    limit: Option<u16>,
}

const DEFAULT_USER_PAGE_LIMIT: u16 = 50;

fn parse_user_kinds(raw: Option<String>) -> Result<Vec<UserKind>, ApiError> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };

    let mut kinds = Vec::new();

    for segment in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let kind = match segment {
            "human" => UserKind::Human,
            "service_account" => UserKind::ServiceAccount,
            "agent" => UserKind::Agent,
            _ => {
                return Err(ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "Invalid user kind filter",
                ));
            }
        };

        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }

    Ok(kinds)
}

impl TryFrom<ListInstanceUsersParams> for InstanceUserQuery {
    type Error = ApiError;

    fn try_from(params: ListInstanceUsersParams) -> Result<Self, Self::Error> {
        let kinds = parse_user_kinds(params.kinds)?;

        let after = match (params.after_display_name, params.after_id) {
            (Some(display_name), Some(id)) => Some(InstanceUserCursor {
                display_name,
                id: id.into(),
            }),
            (None, None) => None,
            _ => {
                return Err(ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "Both after_display_name and after_id are required for pagination",
                ));
            }
        };

        let limit = NonZeroU16::new(params.limit.unwrap_or(DEFAULT_USER_PAGE_LIMIT))
            .ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, "limit must be positive"))?;

        Ok(Self {
            query: params.q,
            kinds,
            include_inactive: params.include_inactive.unwrap_or(false),
            after,
            limit,
        })
    }
}

/// Registers the authenticated plugin RPC endpoints.
pub fn router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Arc<PluginService>: axum::extract::FromRef<S>,
{
    super::no_store(
        OpenApiRouter::default()
            .routes(routes!(handle_describe, handle_rpc))
            .routes(routes!(handle_list_instance_users)),
    )
}

/// Describe a plugin instance and its RPC API manifest.
#[utoipa::path(
    get,
    path = "/api/rpc/{instance_id}",
    tag = "plugins",
    operation_id = "describe_plugin",
    params(("instance_id" = Uuid, Path, description = "Plugin instance identifier")),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Plugin description and API manifest", body = DescribedPluginInstance),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Insufficient scope", body = ErrorResponse),
        (status = 409, description = "A request with this idempotency key is already in progress", body = ErrorResponse),
        (status = 413, description = "RPC payload is too large", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
        (status = 502, description = "Plugin execution failed", body = ErrorResponse),
        (status = 504, description = "Plugin execution timed out", body = ErrorResponse),
    )
)]
async fn handle_describe(
    principal: ApiPrincipal<ApiRead>,
    State(service): State<Arc<PluginService>>,
    WithRejection(Path(instance_id), _): WithRejection<Path<PluginInstanceId>, ApiError>,
) -> Result<Json<DescribedPluginInstance>, RpcHttpError> {
    let described = service.describe_instance(&principal, instance_id).await?;

    Ok(Json(described.into()))
}

/// Invoke a function on a plugin instance.
#[utoipa::path(
    post,
    path = "/api/rpc/{instance_id}",
    tag = "plugins",
    operation_id = "invoke_plugin",
    params(
        ("instance_id" = Uuid, Path, description = "Plugin instance identifier"),
        ("Idempotency-Key" = IdempotencyKey, Header, description = "Client-generated idempotency key for safe retries")
    ),
    request_body = RpcRequest,
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Plugin invocation result or application error", body = RpcResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Insufficient scope", body = ErrorResponse),
        (status = 409, description = "A request with this idempotency key is already in progress", body = ErrorResponse),
        (status = 413, description = "RPC payload is too large", body = ErrorResponse),
        (status = 415, description = "Expected JSON", body = ErrorResponse),
        (status = 422, description = "Invalid request fields", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
        (status = 502, description = "Plugin execution failed", body = ErrorResponse),
        (status = 504, description = "Plugin execution timed out", body = ErrorResponse),
    )
)]
async fn handle_rpc(
    principal: ApiPrincipal<ApiWrite>,
    State(service): State<Arc<PluginService>>,
    RequiredIdempotencyKey(idempotency_key): RequiredIdempotencyKey,
    WithRejection(Path(instance_id), _): WithRejection<Path<PluginInstanceId>, ApiError>,
    WithRejection(Json(data), _): WithRejection<Json<RpcRequest>, ApiError>,
) -> Result<Json<RpcResponse>, RpcHttpError> {
    match service
        .execute_rpc(&principal, instance_id, data, idempotency_key)
        .await
    {
        Ok(data) => Ok(Json(RpcResponse::Ok { data })),
        Err(PluginServiceError::PluginError(error)) => Ok(Json(RpcResponse::Error { error })),
        Err(error) => Err(error.into()),
    }
}

/// List or search users with access to a plugin instance.
#[utoipa::path(
    get,
    path = "/api/rpc/{instance_id}/users",
    tag = "plugins",
    operation_id = "list_instance_users",
    params(
        ("instance_id" = Uuid, Path, description = "Plugin instance identifier"),
        ListInstanceUsersParams
    ),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Page of instance-accessible users", body = InstanceUserPageResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Insufficient scope", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn handle_list_instance_users(
    principal: ApiPrincipal<ApiRead>,
    State(service): State<Arc<PluginService>>,
    WithRejection(Path(instance_id), _): WithRejection<Path<PluginInstanceId>, ApiError>,
    WithRejection(Query(params), _): WithRejection<Query<ListInstanceUsersParams>, ApiError>,
) -> Result<Json<InstanceUserPageResponse>, ApiError> {
    let query = InstanceUserQuery::try_from(params)?;

    let page = service
        .list_instance_users(&principal, instance_id, query)
        .await
        .map_err(|error| match error {
            PluginServiceError::PluginInstanceNotFound => {
                ApiError::new(StatusCode::BAD_REQUEST, "Plugin instance not found")
            }
            PluginServiceError::InvalidRequest(_) => {
                ApiError::new(StatusCode::BAD_REQUEST, "Invalid request")
            }
            other => {
                tracing::error!(%other, "failed to list instance users");

                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
            }
        })?;

    Ok(Json(page.into()))
}

struct RpcHttpError(PluginServiceError);

impl From<PluginServiceError> for RpcHttpError {
    fn from(value: PluginServiceError) -> Self {
        Self(value)
    }
}

impl IntoResponse for RpcHttpError {
    fn into_response(self) -> Response {
        match self.0 {
            PluginServiceError::PluginError(error) => {
                (StatusCode::OK, Json(RpcResponse::Error { error })).into_response()
            }
            PluginServiceError::PluginInstanceNotFound => {
                ApiError::new(StatusCode::BAD_REQUEST, "Plugin instance not found").into_response()
            }
            PluginServiceError::InvalidRequest(_) => {
                ApiError::new(StatusCode::BAD_REQUEST, "Invalid request").into_response()
            }
            PluginServiceError::MissingServerModule => {
                ApiError::new(StatusCode::BAD_REQUEST, "Plugin has no server module")
                    .into_response()
            }
            PluginServiceError::PayloadTooLarge => {
                ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "RPC payload is too large")
                    .into_response()
            }
            PluginServiceError::IdempotencyConflict => ApiError::new(
                StatusCode::CONFLICT,
                "A request with this idempotency key is already in progress",
            )
            .into_response(),
            PluginServiceError::IdempotencyKeyMismatch => ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Idempotency key was already used with a different request payload",
            )
            .into_response(),
            PluginServiceError::Timeout => {
                ApiError::new(StatusCode::GATEWAY_TIMEOUT, "Plugin execution timed out")
                    .into_response()
            }
            PluginServiceError::InternalEngineError(error) => {
                tracing::error!(%error, "failed to load plugin RPC");

                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "Plugin execution failed")
                    .into_response()
            }
            PluginServiceError::PluginFault(error) => {
                tracing::error!(%error, "plugin RPC execution failed");

                ApiError::new(StatusCode::BAD_GATEWAY, "Plugin execution failed").into_response()
            }
        }
    }
}

#[cfg(test)]
pub(in crate::routes) mod tests;
