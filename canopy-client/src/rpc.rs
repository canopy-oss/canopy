use canopy_api_client::{ResponseValue, types as api_types};
use canopy_protocol::rpc::{
    PluginStatus, RPC_MESSAGE_HEADER, RPC_STATUS_HEADER, RpcCode, RpcError,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// Plugin RPC invocation request sent via [`crate::CanopyClient::invoke_rpc`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcRequest {
    pub request_id: Uuid,
    pub function: String,
    pub data: Value,
}

impl RpcRequest {
    /// Creates an [`RpcRequest`] with a freshly generated `request_id`.
    pub fn new(function: impl Into<String>, data: Value) -> Self {
        Self {
            request_id: Uuid::new_v4(),
            function: function.into(),
            data,
        }
    }
}

impl From<RpcRequest> for api_types::RpcRequest {
    fn from(value: RpcRequest) -> Self {
        Self {
            request_id: value.request_id,
            function: value.function,
            data: value.data,
        }
    }
}

impl From<canopy_protocol::rpc::RpcRequest> for RpcRequest {
    fn from(value: canopy_protocol::rpc::RpcRequest) -> Self {
        Self {
            request_id: value.request_id,
            function: value.function,
            data: value.data,
        }
    }
}

/// Decoded JSON payload returned by a successful plugin RPC invocation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RpcResponse(pub Value);

impl RpcResponse {
    /// Consumes the response and returns the underlying JSON payload.
    pub fn into_inner(self) -> Value {
        self.0
    }
}

impl TryFrom<ResponseValue<Value>> for RpcResponse {
    type Error = RpcError;

    fn try_from(response: ResponseValue<Value>) -> Result<Self, Self::Error> {
        let raw_status = response
            .headers()
            .get(RPC_STATUS_HEADER)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| {
                RpcError::Other(anyhow::anyhow!(
                    "missing {RPC_STATUS_HEADER} response header"
                ))
            })?;

        let code_u8 = raw_status.parse::<u8>().map_err(|_| {
            RpcError::Other(anyhow::anyhow!(
                "invalid {RPC_STATUS_HEADER} header: {raw_status}"
            ))
        })?;

        let code = RpcCode::try_from(code_u8).map_err(|_| {
            RpcError::Other(anyhow::anyhow!(
                "unknown {RPC_STATUS_HEADER} code: {code_u8}"
            ))
        })?;

        if code == RpcCode::Ok {
            return Ok(Self(response.into_inner()));
        }

        let message = response
            .headers()
            .get(RPC_MESSAGE_HEADER)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();

        let details = match response.into_inner() {
            Value::Null => None,
            value => Some(value),
        };

        Err(RpcError::Plugin(PluginStatus {
            code,
            message,
            details,
        }))
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use reqwest::{
        StatusCode,
        header::{HeaderMap, HeaderName, HeaderValue},
    };
    use serde_json::json;

    use super::*;

    fn rpc_headers(status: &'static str, message: Option<&'static str>) -> HeaderMap {
        let mut headers = HeaderMap::new();

        headers.insert(
            HeaderName::from_static(RPC_STATUS_HEADER),
            HeaderValue::from_static(status),
        );

        if let Some(message) = message {
            headers.insert(
                HeaderName::from_static(RPC_MESSAGE_HEADER),
                HeaderValue::from_static(message),
            );
        }

        headers
    }

    #[test]
    fn decodes_success_and_plugin_errors_from_response_value() {
        let ok = RpcResponse::try_from(ResponseValue::new(
            json!({ "ok": true }),
            StatusCode::OK,
            rpc_headers("0", None),
        ))
        .unwrap();

        assert_eq!(ok, RpcResponse(json!({ "ok": true })));

        let err = RpcResponse::try_from(ResponseValue::new(
            Value::Null,
            StatusCode::OK,
            rpc_headers("3", Some("invalid input")),
        ))
        .unwrap_err();

        assert!(matches!(
            err,
            RpcError::Plugin(PluginStatus {
                code: RpcCode::InvalidArgument,
                ref message,
                details: None,
            }) if message == "invalid input"
        ));

        let detailed = RpcResponse::try_from(ResponseValue::new(
            json!({ "field": "title" }),
            StatusCode::OK,
            rpc_headers("3", Some("invalid title")),
        ))
        .unwrap_err();

        assert!(matches!(
            detailed,
            RpcError::Plugin(PluginStatus {
                code: RpcCode::InvalidArgument,
                ref message,
                details: Some(ref details),
            }) if message == "invalid title" && details == &json!({ "field": "title" })
        ));

        let missing = RpcResponse::try_from(ResponseValue::new(
            Value::Null,
            StatusCode::OK,
            HeaderMap::new(),
        ))
        .unwrap_err();

        assert!(matches!(missing, RpcError::Other(_)));
    }
}
