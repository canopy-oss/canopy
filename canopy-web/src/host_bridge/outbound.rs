use anyhow::anyhow;
use async_trait::async_trait;
use canopy_host_bridge::{OutboundConnection, PluginStatus, RpcCode, RpcError, RpcRequest};
use dioxus::prelude::*;
use gloo_net::http::Request;
use serde_json::Value;

use canopy_protocol::rpc::{RPC_MESSAGE_HEADER, RPC_STATUS_HEADER};

/// Sends host requests to a plugin instance over the HTTP RPC endpoint.
#[derive(Clone)]
pub struct OutboundHostConnection {
    session_expired: SyncSignal<bool>,
}

impl OutboundHostConnection {
    pub fn new(session_expired: SyncSignal<bool>) -> Self {
        Self { session_expired }
    }
}

#[async_trait(?Send)]
impl OutboundConnection for OutboundHostConnection {
    async fn send_request(
        &self,
        connection_id: &str,
        request: RpcRequest,
    ) -> Result<Value, RpcError> {
        let mut session_expired = self.session_expired;

        // TODO: Retry transient transport/5xx failures once the RPC endpoint is idempotent.
        let response = Request::post(&format!("/api/rpc/{connection_id}"))
            .json(&request)
            .map_err(|error| RpcError::Other(anyhow!("{error}")))?
            .send()
            .await
            .map_err(|error| RpcError::Other(anyhow!("{error}")))?;

        let status = response.status();

        if status == 401 {
            session_expired.set(true);
        }

        if status != 200 {
            let message = response
                .text()
                .await
                .unwrap_or_else(|_| response.status_text());

            return Err(RpcError::Other(anyhow!(
                "RPC transport failure ({status}): {message}"
            )));
        }

        let rpc_code = parse_rpc_code(response.headers().get(RPC_STATUS_HEADER))?;

        if rpc_code == RpcCode::Ok {
            return response
                .json::<Value>()
                .await
                .map_err(|error| RpcError::Other(anyhow!("invalid JSON RPC body: {error}")));
        }

        let message = response
            .headers()
            .get(RPC_MESSAGE_HEADER)
            .unwrap_or_default();

        let body = response
            .text()
            .await
            .map_err(|error| RpcError::Other(anyhow!("{error}")))?;

        let details = if body.is_empty() {
            None
        } else {
            Some(serde_json::from_str::<Value>(&body)?)
        };

        Err(RpcError::Plugin(PluginStatus {
            code: rpc_code,
            message,
            details,
        }))
    }
}

fn parse_rpc_code(header: Option<String>) -> Result<RpcCode, RpcError> {
    let raw = header
        .ok_or_else(|| RpcError::Other(anyhow!("missing {RPC_STATUS_HEADER} response header")))?;

    let code = raw
        .parse::<u8>()
        .map_err(|_| RpcError::Other(anyhow!("invalid {RPC_STATUS_HEADER} header: {raw}")))?;

    RpcCode::try_from(code)
        .map_err(|_| RpcError::Other(anyhow!("unknown {RPC_STATUS_HEADER} code: {code}")))
}
