//! RPC request, status, schema, and error wire types.

pub mod schema;

pub use schema::{
    AdditionalProperties, EnumVariantSchema, EventDescriptor, MethodDescriptor, ParameterSchema,
    PluginApiManifest, SchemaType,
};

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

/// Canopy plugin application-level RPC error codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum RpcCode {
    InvalidArgument,
    NotFound,
    Conflict,
    PermissionDenied,
    Unimplemented,
    Internal,
}

impl RpcCode {
    /// Returns the canonical `snake_case` wire name for this error code.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidArgument => "invalid_argument",
            Self::NotFound => "not_found",
            Self::Conflict => "conflict",
            Self::PermissionDenied => "permission_denied",
            Self::Unimplemented => "unimplemented",
            Self::Internal => "internal",
        }
    }
}

impl fmt::Display for RpcCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl TryFrom<&str> for RpcCode {
    type Error = String;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "invalid_argument" => Ok(Self::InvalidArgument),
            "not_found" => Ok(Self::NotFound),
            "conflict" => Ok(Self::Conflict),
            "permission_denied" => Ok(Self::PermissionDenied),
            "unimplemented" => Ok(Self::Unimplemented),
            "internal" => Ok(Self::Internal),
            other => Err(other.to_owned()),
        }
    }
}

impl FromStr for RpcCode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::try_from(s)
    }
}

/// Application-level error returned by a plugin invocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[error("{message}")]
pub struct PluginStatus {
    pub code: RpcCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub details: Option<Value>,
}

impl PluginStatus {
    pub fn new(code: RpcCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            details: None,
        }
    }

    pub fn with_details(code: RpcCode, message: impl Into<String>, details: Value) -> Self {
        Self {
            code,
            message: message.into(),
            details: Some(details),
        }
    }

    /// Decode the optional structured error details into `E`.
    pub fn decode_details<E: DeserializeOwned>(&self) -> Option<Result<E, serde_json::Error>> {
        self.details
            .as_ref()
            .map(|value| serde_json::from_value(value.clone()))
    }
}

/// RPC error returned by the host bridge and plugin client.
#[derive(Debug, thiserror::Error)]
pub enum RpcError<E = PluginStatus> {
    /// Plugin executed and returned an application-level error.
    #[error("{0}")]
    Plugin(E),
    /// Host, runtime, transport, or encoding failure opaque to the plugin.
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl From<PluginStatus> for RpcError<PluginStatus> {
    fn from(value: PluginStatus) -> Self {
        Self::Plugin(value)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
enum RpcErrorWire {
    Plugin(PluginStatus),
    Other(String),
}

impl Serialize for RpcError<PluginStatus> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Plugin(status) => RpcErrorWire::Plugin(status.clone()).serialize(serializer),
            Self::Other(error) => RpcErrorWire::Other(error.to_string()).serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for RpcError<PluginStatus> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match RpcErrorWire::deserialize(deserializer)? {
            RpcErrorWire::Plugin(status) => Ok(Self::Plugin(status)),
            RpcErrorWire::Other(message) => Ok(Self::Other(anyhow::Error::msg(message))),
        }
    }
}

impl<E> From<serde_json::Error> for RpcError<E> {
    fn from(value: serde_json::Error) -> Self {
        Self::Other(value.into())
    }
}

/// Plugin RPC invocation payload carrying the target function name and JSON arguments.
#[derive(Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RpcRequest {
    pub function: String,
    pub data: Value,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rpc_code_round_trips_valid_string_values() {
        for code in [
            RpcCode::InvalidArgument,
            RpcCode::NotFound,
            RpcCode::Conflict,
            RpcCode::PermissionDenied,
            RpcCode::Unimplemented,
            RpcCode::Internal,
        ] {
            let parsed: RpcCode = code.as_str().parse().unwrap();

            assert_eq!(parsed, code);
        }

        assert_eq!(
            RpcCode::try_from("unknown_code"),
            Err("unknown_code".into())
        );
    }

    #[test]
    fn decodes_plugin_status_details_and_rpc_error_round_trip() {
        #[derive(Debug, PartialEq, Eq, Deserialize)]
        struct DomainError {
            field: String,
        }

        let status = PluginStatus::with_details(
            RpcCode::InvalidArgument,
            "invalid title",
            serde_json::json!({ "field": "title" }),
        );

        assert_eq!(
            status.decode_details::<DomainError>().unwrap().unwrap(),
            DomainError {
                field: "title".into()
            }
        );

        let err: RpcError = RpcError::Other(anyhow::anyhow!("plugin fault"));
        let encoded = serde_json::to_string(&err).unwrap();
        let decoded: RpcError = serde_json::from_str(&encoded).unwrap();

        assert!(matches!(
            decoded,
            RpcError::Other(error) if error.to_string() == "plugin fault"
        ));
    }
}
