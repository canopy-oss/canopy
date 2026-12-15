//! RPC request, response, status, handshake, schema, and error wire types.

pub mod schema;

pub use schema::{
    AdditionalProperties, CanopyParameter, EnumVariantSchema, MethodDescriptor, ParameterSchema,
    PluginApiManifest, SchemaType,
};

use anyhow::anyhow;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use uuid::Uuid;

use crate::events::HostBusEvent;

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

/// Handshake request sent by a plugin to open an RPC channel with the host.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginConnectionOpen {
    pub connection_id: Uuid,
}

/// Handshake response sent by the host to accept or reject a plugin RPC channel.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginConnectionEstablish {
    pub connection_id: Uuid,
    pub connected: bool,
}

/// Envelope used by transports that multiplex requests over a message channel.
#[derive(Debug, Serialize, Deserialize)]
pub struct RpcRequest {
    pub request_id: Uuid,
    pub function: String,
    pub data: Value,
}

/// Message sent from a plugin to the host over its message port.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum PluginMessage {
    RpcRequest(RpcRequest),
    Close,
}

/// Message sent from the host to a plugin over its message port.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum HostMessage {
    RpcResponse(RpcResponse),
    BusEvent(HostBusEvent),
}

/// Envelope sent back to a plugin over its host bridge channel.
#[derive(Debug, Serialize, Deserialize)]
pub struct RpcResponse {
    pub request_id: Uuid,
    pub result: Result<Value, RpcError>,
}

impl RpcResponse {
    /// Validate the response request ID and decode the `Ok` payload into `Resp`.
    pub fn decode<Resp: DeserializeOwned>(self, request_id: Uuid) -> Result<Resp, RpcError> {
        if self.request_id != request_id {
            return Err(RpcError::Other(anyhow!("RPC response ID mismatch")));
        }

        match self.result {
            Ok(data) => Ok(serde_json::from_value(data)?),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_envelopes_round_trip() {
        let connection_id = Uuid::from_u128(42);
        let open = PluginConnectionOpen { connection_id };

        let establish = PluginConnectionEstablish {
            connection_id,
            connected: true,
        };

        let open_json = serde_json::to_string(&open).unwrap();
        let establish_json = serde_json::to_string(&establish).unwrap();

        assert_eq!(
            serde_json::from_str::<PluginConnectionOpen>(&open_json).unwrap(),
            open
        );

        assert_eq!(
            serde_json::from_str::<PluginConnectionEstablish>(&establish_json).unwrap(),
            establish
        );
    }

    #[test]
    fn rpc_code_round_trips_valid_u8_values() {
        for raw in 0u8..=16 {
            let code = RpcCode::try_from(raw).unwrap();

            assert_eq!(code as u8, raw);
        }

        assert_eq!(RpcCode::try_from(17), Err(17));
    }

    #[test]
    fn decodes_typed_responses_and_errors() {
        #[derive(Debug, PartialEq, Eq, Deserialize)]
        struct DomainError {
            field: String,
        }

        let request_id = Uuid::from_u128(1);

        let ok = RpcResponse {
            request_id,
            result: Ok(serde_json::json!("test")),
        };

        assert_eq!(ok.decode::<String>(request_id).unwrap(), "test");

        let plugin_err = RpcResponse {
            request_id,
            result: Err(RpcError::Plugin(PluginStatus::with_details(
                RpcCode::InvalidArgument,
                "invalid title",
                serde_json::json!({ "field": "title" }),
            ))),
        };

        let Err(RpcError::Plugin(status)) = plugin_err.decode::<String>(request_id) else {
            panic!("expected plugin status error");
        };

        assert_eq!(status.code, RpcCode::InvalidArgument);
        assert_eq!(status.message, "invalid title");

        assert_eq!(
            status.decode_details::<DomainError>().unwrap().unwrap(),
            DomainError {
                field: "title".into()
            }
        );

        let other_err = RpcResponse {
            request_id,
            result: Err(RpcError::Other(anyhow!("wasm trap"))),
        };

        let encoded = serde_json::to_string(&other_err).unwrap();
        let decoded: RpcResponse = serde_json::from_str(&encoded).unwrap();

        assert!(matches!(
            decoded.decode::<String>(request_id),
            Err(RpcError::Other(error)) if error.to_string() == "wasm trap"
        ));

        let mismatched = RpcResponse {
            request_id: Uuid::nil(),
            result: Ok(serde_json::json!("test")),
        };

        assert!(matches!(
            mismatched.decode::<String>(request_id),
            Err(RpcError::Other(_))
        ));
    }

    #[test]
    fn plugin_and_host_port_messages_round_trip() {
        let request_id = Uuid::from_u128(7);

        let rpc_msg = PluginMessage::RpcRequest(RpcRequest {
            request_id,
            function: "list".into(),
            data: serde_json::json!({ "limit": 10 }),
        });

        let rpc_json = serde_json::to_string(&rpc_msg).unwrap();
        let decoded_rpc: PluginMessage = serde_json::from_str(&rpc_json).unwrap();

        assert!(matches!(
            decoded_rpc,
            PluginMessage::RpcRequest(req) if req.request_id == request_id && req.function == "list"
        ));

        let close_json = serde_json::to_string(&PluginMessage::Close).unwrap();

        assert!(matches!(
            serde_json::from_str::<PluginMessage>(&close_json).unwrap(),
            PluginMessage::Close
        ));

        let bus_msg = HostMessage::BusEvent(HostBusEvent::HostLinkStateChange {
            state: crate::events::HostLinkState::Connected,
        });

        let bus_json = serde_json::to_string(&bus_msg).unwrap();

        assert!(matches!(
            serde_json::from_str::<HostMessage>(&bus_json).unwrap(),
            HostMessage::BusEvent(HostBusEvent::HostLinkStateChange {
                state: crate::events::HostLinkState::Connected,
            })
        ));

        let resp_msg = HostMessage::RpcResponse(RpcResponse {
            request_id,
            result: Ok(serde_json::json!("ok")),
        });

        let resp_json = serde_json::to_string(&resp_msg).unwrap();

        assert!(matches!(
            serde_json::from_str::<HostMessage>(&resp_json).unwrap(),
            HostMessage::RpcResponse(resp) if resp.request_id == request_id
        ));
    }
}

/// HTTP header carrying the numeric gRPC-style RPC status code (`0..=16`).
pub const RPC_STATUS_HEADER: &str = "x-rpc-status";

/// HTTP header carrying the human-readable RPC status message on plugin errors.
pub const RPC_MESSAGE_HEADER: &str = "x-rpc-message";
