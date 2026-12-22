//! RPC request, status, schema, and error wire types.

pub mod schema;

pub use schema::{
    AdditionalProperties, EnumVariantSchema, EventDescriptor, MethodDescriptor, ParameterSchema,
    PluginApiManifest, SchemaType,
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use uuid::Uuid;

/// HTTP header carrying the numeric gRPC-style RPC status code (`0..=16`).
pub const RPC_STATUS_HEADER: &str = "x-rpc-status";

/// HTTP header carrying the human-readable RPC status message on plugin errors.
pub const RPC_MESSAGE_HEADER: &str = "x-rpc-message";

/// Standard gRPC status codes (`0..=16`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum RpcCode {
    Ok = 0,
    Cancelled = 1,
    Unknown = 2,
    InvalidArgument = 3,
    DeadlineExceeded = 4,
    NotFound = 5,
    AlreadyExists = 6,
    PermissionDenied = 7,
    ResourceExhausted = 8,
    FailedPrecondition = 9,
    Aborted = 10,
    OutOfRange = 11,
    Unimplemented = 12,
    Internal = 13,
    Unavailable = 14,
    DataLoss = 15,
    Unauthenticated = 16,
}

impl TryFrom<u8> for RpcCode {
    type Error = u8;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Ok),
            1 => Ok(Self::Cancelled),
            2 => Ok(Self::Unknown),
            3 => Ok(Self::InvalidArgument),
            4 => Ok(Self::DeadlineExceeded),
            5 => Ok(Self::NotFound),
            6 => Ok(Self::AlreadyExists),
            7 => Ok(Self::PermissionDenied),
            8 => Ok(Self::ResourceExhausted),
            9 => Ok(Self::FailedPrecondition),
            10 => Ok(Self::Aborted),
            11 => Ok(Self::OutOfRange),
            12 => Ok(Self::Unimplemented),
            13 => Ok(Self::Internal),
            14 => Ok(Self::Unavailable),
            15 => Ok(Self::DataLoss),
            16 => Ok(Self::Unauthenticated),
            other => Err(other),
        }
    }
}

/// Application-level error returned by a plugin invocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{message}")]
pub struct PluginStatus {
    pub code: RpcCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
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

/// Envelope used by transports that multiplex requests over a message channel.
#[derive(Debug, Serialize, Deserialize)]
pub struct RpcRequest {
    pub request_id: Uuid,
    pub function: String,
    pub data: Value,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rpc_code_round_trips_valid_u8_values() {
        for raw in 0u8..=16 {
            let code = RpcCode::try_from(raw).unwrap();

            assert_eq!(code as u8, raw);
        }

        assert_eq!(RpcCode::try_from(17), Err(17));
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
