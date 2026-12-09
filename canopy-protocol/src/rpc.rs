//! RPC request, response, and error wire types.

use serde::{Deserialize, Serialize};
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
