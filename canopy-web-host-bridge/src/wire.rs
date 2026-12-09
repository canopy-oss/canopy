use anyhow::anyhow;
use canopy_protocol::rpc::{RpcError, RpcResponse};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use uuid::Uuid;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PluginConnectionOpen {
    pub(crate) connection_id: Uuid,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PluginConnectionEstablish {
    pub(crate) connection_id: Uuid,
    pub(crate) connected: bool,
}

pub(crate) fn transport_error(value: impl std::fmt::Debug) -> RpcError {
    RpcError::Transport(anyhow!("{value:?}"))
}

pub(crate) fn encoding_error(error: impl std::fmt::Display) -> RpcError {
    RpcError::EncodingError(anyhow!("{error}"))
}

pub(crate) fn decode_response<Resp: DeserializeOwned>(
    request_id: Uuid,
    response: RpcResponse,
) -> Result<Resp, RpcError> {
    if response.request_id != request_id {
        return Err(RpcError::Transport(anyhow!("RPC response ID mismatch")));
    }

    match response.code {
        Some(200..=299) => Ok(serde_json::from_value(response.data)?),
        Some(code) => Err(RpcError::Remote {
            code,
            message: response.data.to_string(),
        }),
        None => Err(RpcError::Transport(anyhow!(response.data.to_string()))),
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

            let result = decode_response::<String>(request_id, response);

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
