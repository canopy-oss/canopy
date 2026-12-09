//! RPC request, response, handshake, and error wire types.

use anyhow::anyhow;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum RpcError {
    #[error("encoding error: {0}")]
    EncodingError(anyhow::Error),
    #[error("transport error: {0}")]
    Transport(anyhow::Error),
    #[error("request aborted")]
    Canceled,
    #[error("RPC failed ({code}): {message}")]
    Remote { code: u16, message: String },
}

impl From<serde_json::Error> for RpcError {
    fn from(value: serde_json::Error) -> Self {
        Self::EncodingError(value.into())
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

#[derive(Debug, Serialize, Deserialize)]
pub struct RpcResponse {
    pub request_id: Uuid,
    pub code: Option<u16>,
    pub data: Value,
}

impl RpcResponse {
    /// Validate the response request ID and decode a 2xx payload into `Resp`.
    pub fn decode<Resp: DeserializeOwned>(self, request_id: Uuid) -> Result<Resp, RpcError> {
        if self.request_id != request_id {
            return Err(RpcError::Transport(anyhow!("RPC response ID mismatch")));
        }

        match self.code {
            Some(200..=299) => Ok(serde_json::from_value(self.data)?),
            Some(code) => Err(RpcError::Remote {
                code,
                message: self.data.to_string(),
            }),
            None => Err(RpcError::Transport(anyhow!(self.data.to_string()))),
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
    fn decodes_typed_responses_and_rejects_failures() {
        let request_id = Uuid::from_u128(1);

        for (code, response_id) in [
            (Some(200), request_id),
            (Some(400), request_id),
            (None, request_id),
            (Some(200), Uuid::nil()),
        ] {
            let response = RpcResponse {
                request_id: response_id,
                code,
                data: serde_json::json!("test"),
            };

            let result = response.decode::<String>(request_id);

            match (code, response_id == request_id) {
                (Some(200), true) => assert_eq!(result.unwrap(), "test"),
                (Some(400), true) => {
                    assert!(matches!(result, Err(RpcError::Remote { code: 400, .. })));
                }
                _ => assert!(matches!(result, Err(RpcError::Transport(_)))),
            }
        }
    }
}
