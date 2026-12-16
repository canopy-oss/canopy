use std::{collections::BTreeMap, sync::Arc};

use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderName, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use axum_extra::extract::WithRejection;
use canopy_protocol::{
    PluginInstanceId,
    rpc::{RPC_MESSAGE_HEADER, RPC_STATUS_HEADER},
};
use canopy_services::rpc::{PluginService, PluginServiceError};
use serde::{Deserialize, Serialize};
use serde_json::{Number as SerdeNumber, Value};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use super::{
    ApiError, ErrorResponse,
    extractors::session::{ApiPrincipal, ApiRead, ApiWrite},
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

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct RpcRequest {
    request_id: Uuid,
    function: String,
    data: Value,
}

impl From<RpcRequest> for canopy_protocol::rpc::RpcRequest {
    fn from(value: RpcRequest) -> Self {
        Self {
            request_id: value.request_id,
            function: value.function,
            data: value.data,
        }
    }
}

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

/// Successful RPC HTTP response wrapping a JSON payload with `x-rpc-status: 0`.
pub struct RpcResponseBody<T>(pub T);

impl<T: Serialize> IntoResponse for RpcResponseBody<T> {
    fn into_response(self) -> Response {
        (
            [(
                HeaderName::from_static(RPC_STATUS_HEADER),
                HeaderValue::from_static("0"),
            )],
            Json(self.0),
        )
            .into_response()
    }
}

/// Registers the authenticated plugin RPC endpoints.
pub fn router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Arc<PluginService>: axum::extract::FromRef<S>,
{
    super::no_store(OpenApiRouter::default().routes(routes!(handle_describe, handle_rpc)))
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
    params(("instance_id" = Uuid, Path, description = "Plugin instance identifier")),
    request_body = RpcRequest,
    security(("session" = []), ("bearer" = [])),
    responses(
        (
            status = 200,
            description = "Plugin function response",
            body = Value,
            headers(
                ("x-rpc-status" = u8, description = "Numeric RPC status code (0 for success, 1-16 for plugin errors)"),
                ("x-rpc-message" = String, description = "Human-readable error message when x-rpc-status is non-zero")
            )
        ),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Insufficient scope", body = ErrorResponse),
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
    WithRejection(Path(instance_id), _): WithRejection<Path<PluginInstanceId>, ApiError>,
    WithRejection(Json(data), _): WithRejection<Json<RpcRequest>, ApiError>,
) -> Result<RpcResponseBody<Value>, RpcHttpError> {
    let data = service
        .execute_rpc(&principal, instance_id, data.into())
        .await?;

    Ok(RpcResponseBody(data))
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
            PluginServiceError::PluginError(status) => {
                let mut response = match status.details {
                    Some(details) => (StatusCode::OK, Json(details)).into_response(),
                    None => StatusCode::OK.into_response(),
                };

                response.headers_mut().insert(
                    HeaderName::from_static(RPC_STATUS_HEADER),
                    HeaderValue::from(u16::from(status.code as u8)),
                );

                if let Ok(message) = HeaderValue::from_str(&status.message) {
                    response
                        .headers_mut()
                        .insert(HeaderName::from_static(RPC_MESSAGE_HEADER), message);
                }

                response
            }
            PluginServiceError::PluginInstanceNotFound => {
                ApiError::new(StatusCode::BAD_REQUEST, "Plugin instance not found").into_response()
            }
            PluginServiceError::MissingServerModule => {
                ApiError::new(StatusCode::BAD_REQUEST, "Plugin has no server module")
                    .into_response()
            }
            PluginServiceError::PayloadTooLarge => {
                ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "RPC payload is too large")
                    .into_response()
            }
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
