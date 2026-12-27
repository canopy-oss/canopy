use std::{path::PathBuf, time::Duration};

use agent_client_protocol::{
    AcpAgent, AcpAgentConfig, Agent, Client, DynConnectTo, ErrorCode,
    schema::ProtocolVersion,
    v1::{
        ConnectionTo,
        schema::{
            CancelNotification, ContentBlock, Implementation, InitializeRequest,
            LoadSessionRequest, McpServer, NewSessionRequest, PermissionOptionKind, PromptRequest,
            RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
            SelectedPermissionOutcome, SessionId, SessionNotification, SessionUpdate,
        },
    },
};
use agent_client_protocol_http::HttpClient;
use async_trait::async_trait;
use futures::StreamExt;
use moka::sync::Cache;
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderName, HeaderValue};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tracing::Instrument;

use crate::{AcpClient, AcpClientError, AcpEndpoint, AgentEventStream, AgentStreamMessage};

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const DEFAULT_MAX_CACHED_HTTP_CLIENTS: u64 = 256;
const DEFAULT_STREAM_BUFFER_CAPACITY: usize = 256;

/// Policy for answering incoming ACP `session/request_permission` requests during prompt runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PermissionPolicy {
    /// Approve permission requests using the narrowest allow option (`allow_once`, then `allow_always`).
    #[default]
    AutoApprove,
    /// Decline permission requests using the narrowest reject option (`reject_once`, then `reject_always`).
    AutoDecline,
}

impl PermissionPolicy {
    fn respond(self, request: &RequestPermissionRequest) -> RequestPermissionResponse {
        let preferred_kinds = match self {
            Self::AutoApprove => [
                PermissionOptionKind::AllowOnce,
                PermissionOptionKind::AllowAlways,
            ],
            Self::AutoDecline => [
                PermissionOptionKind::RejectOnce,
                PermissionOptionKind::RejectAlways,
            ],
        };

        let option_id = preferred_kinds.iter().find_map(|kind| {
            request
                .options
                .iter()
                .find(|option| option.kind == *kind)
                .map(|option| option.option_id.clone())
        });

        match option_id {
            Some(id) => RequestPermissionResponse::new(RequestPermissionOutcome::Selected(
                SelectedPermissionOutcome::new(id),
            )),
            None => RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled),
        }
    }
}

/// Configuration for [`crate::AcpSdkClient`].
#[derive(Debug, Clone)]
pub struct AcpClientConfig {
    pub connect_timeout: Duration,
    pub request_timeout: Duration,
    pub max_cached_http_clients: u64,
    pub stream_buffer_capacity: usize,
    pub permission_policy: PermissionPolicy,
}

impl Default for AcpClientConfig {
    fn default() -> Self {
        Self {
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            max_cached_http_clients: DEFAULT_MAX_CACHED_HTTP_CLIENTS,
            stream_buffer_capacity: DEFAULT_STREAM_BUFFER_CAPACITY,
            permission_policy: PermissionPolicy::default(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct HttpClientKey {
    endpoint_url: String,
    bearer_token: Option<String>,
    headers: Vec<(String, String)>,
}

/// ACP transport adapter supporting both HTTP/SSE/WebSocket and local stdio agents.
#[derive(Clone)]
pub struct AcpSdkClient {
    config: AcpClientConfig,
    http_clients: Cache<HttpClientKey, HttpClient>,
}

impl Default for AcpSdkClient {
    fn default() -> Self {
        Self::new(AcpClientConfig::default())
    }
}

impl std::fmt::Debug for AcpSdkClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AcpSdkClient")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl AcpSdkClient {
    pub fn new(config: AcpClientConfig) -> Self {
        let http_clients = Cache::new(config.max_cached_http_clients);

        Self {
            config,
            http_clients,
        }
    }

    fn http_client(
        &self,
        endpoint_url: &url::Url,
        bearer_token: Option<&str>,
        headers: &[(String, String)],
    ) -> Result<HttpClient, AcpClientError> {
        let key = HttpClientKey {
            endpoint_url: endpoint_url.as_str().to_owned(),
            bearer_token: bearer_token.map(str::to_owned),
            headers: headers.to_vec(),
        };

        if let Some(cached) = self.http_clients.get(&key) {
            return Ok(cached);
        }

        let mut header_map = HeaderMap::new();

        if let Some(token) = bearer_token {
            let value = HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|error| AcpClientError::InvalidEndpoint(error.into()))?;

            header_map.insert(AUTHORIZATION, value);
        }

        for (name, val) in headers {
            let header_name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|error| AcpClientError::InvalidEndpoint(error.into()))?;

            let header_value = HeaderValue::from_str(val)
                .map_err(|error| AcpClientError::InvalidEndpoint(error.into()))?;

            header_map.insert(header_name, header_value);
        }

        let connect_timeout = self.config.connect_timeout;
        let request_timeout = self.config.request_timeout;

        let built = HttpClient::builder_with_endpoint(endpoint_url.as_str())
            .configure_http(move |http| {
                http.default_headers(header_map)
                    .connect_timeout(connect_timeout)
                    .timeout(request_timeout)
            })
            .build()
            .map_err(|error| AcpClientError::InvalidEndpoint(error.into()))?;

        self.http_clients.insert(key, built.clone());

        Ok(built)
    }

    fn stdio_agent(&self, command: &str, args: &[String], env: &[(String, String)]) -> AcpAgent {
        let config = AcpAgentConfig::new(command)
            .args(args.iter().cloned())
            .envs(env.iter().cloned());

        AcpAgent::new(config)
    }

    fn peer(&self, endpoint: &AcpEndpoint) -> Result<DynConnectTo<Client>, AcpClientError> {
        match endpoint {
            AcpEndpoint::Http {
                endpoint_url,
                bearer_token,
                headers,
            } => Ok(DynConnectTo::new(self.http_client(
                endpoint_url,
                bearer_token.as_deref(),
                headers,
            )?)),
            AcpEndpoint::Stdio { command, args, env } => {
                Ok(DynConnectTo::new(self.stdio_agent(command, args, env)))
            }
        }
    }
}

async fn initialize(cx: &ConnectionTo<Agent>) -> Result<(), agent_client_protocol::Error> {
    let request = InitializeRequest::new(ProtocolVersion::V1)
        .client_info(Implementation::new("canopy", env!("CARGO_PKG_VERSION")));

    let response = cx.send_request(request).block_task().await?;

    if !response.agent_capabilities.load_session {
        return Err(agent_client_protocol::Error::method_not_found());
    }

    Ok(())
}

#[async_trait]
impl AcpClient for AcpSdkClient {
    async fn new_session(
        &self,
        endpoint: &AcpEndpoint,
        mcp_servers: Vec<McpServer>,
    ) -> Result<SessionId, AcpClientError> {
        let peer = self.peer(endpoint)?;
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));

        Client
            .v1()
            .connect_with(peer, async move |cx: ConnectionTo<Agent>| {
                initialize(&cx).await?;

                let request = NewSessionRequest::new(cwd).mcp_servers(mcp_servers);
                let response = cx.send_request(request).block_task().await?;

                Ok(response.session_id)
            })
            .await
            .map_err(AcpClientError::from)
    }

    async fn new_session_and_prompt(
        &self,
        endpoint: &AcpEndpoint,
        mcp_servers: Vec<McpServer>,
        prompt: Vec<ContentBlock>,
    ) -> Result<SessionId, AcpClientError> {
        let peer = self.peer(endpoint)?;
        let permission_policy = self.config.permission_policy;
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));

        Client
            .v1()
            .on_receive_request(
                async move |request: RequestPermissionRequest, responder, _cx| {
                    responder.respond(permission_policy.respond(&request))
                },
                agent_client_protocol::on_receive_request!(),
            )
            .connect_with(peer, async move |cx: ConnectionTo<Agent>| {
                initialize(&cx).await?;

                let new_request = NewSessionRequest::new(cwd).mcp_servers(mcp_servers);
                let response = cx.send_request(new_request).block_task().await?;
                let session_id = response.session_id;

                let prompt_request = PromptRequest::new(session_id.clone(), prompt);

                cx.send_request(prompt_request).block_task().await?;

                Ok(session_id)
            })
            .await
            .map_err(AcpClientError::from)
    }

    async fn prompt(
        &self,
        endpoint: &AcpEndpoint,
        session_id: &SessionId,
        mcp_servers: Vec<McpServer>,
        prompt: Vec<ContentBlock>,
    ) -> Result<(), AcpClientError> {
        let peer = self.peer(endpoint)?;
        let session_id = session_id.clone();
        let permission_policy = self.config.permission_policy;
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));

        Client
            .v1()
            .on_receive_request(
                async move |request: RequestPermissionRequest, responder, _cx| {
                    responder.respond(permission_policy.respond(&request))
                },
                agent_client_protocol::on_receive_request!(),
            )
            .connect_with(peer, async move |cx: ConnectionTo<Agent>| {
                initialize(&cx).await?;

                let load =
                    LoadSessionRequest::new(session_id.clone(), cwd).mcp_servers(mcp_servers);

                cx.send_request(load).block_task().await?;

                let request = PromptRequest::new(session_id, prompt);

                cx.send_request(request).block_task().await?;

                Ok(())
            })
            .await
            .map_err(AcpClientError::from)
    }

    async fn cancel(
        &self,
        endpoint: &AcpEndpoint,
        session_id: &SessionId,
    ) -> Result<(), AcpClientError> {
        let peer = self.peer(endpoint)?;
        let session_id = session_id.clone();
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));

        Client
            .v1()
            .connect_with(peer, async move |cx: ConnectionTo<Agent>| {
                initialize(&cx).await?;

                let load = LoadSessionRequest::new(session_id.clone(), cwd);

                cx.send_request(load).block_task().await?;

                cx.send_notification(CancelNotification::new(session_id))?;

                Ok(())
            })
            .await
            .map_err(AcpClientError::from)
    }

    async fn get_transcript(
        &self,
        endpoint: &AcpEndpoint,
        session_id: &SessionId,
    ) -> Result<Vec<SessionUpdate>, AcpClientError> {
        let mut stream = self.stream_session(endpoint, session_id).await?;
        let mut updates = Vec::new();

        while let Some(item) = stream.next().await {
            match item? {
                AgentStreamMessage::Event { update } => updates.push(*update),
                AgentStreamMessage::ReplayComplete => break,
                AgentStreamMessage::Error { message } => {
                    return Err(AcpClientError::Unavailable(anyhow::anyhow!(message)));
                }
            }
        }

        Ok(updates)
    }

    async fn stream_session(
        &self,
        endpoint: &AcpEndpoint,
        session_id: &SessionId,
    ) -> Result<AgentEventStream, AcpClientError> {
        let peer = self.peer(endpoint)?;
        let target_id = session_id.clone();
        let filter_id = target_id.clone();

        let (tx, rx) = mpsc::channel::<Result<AgentStreamMessage, AcpClientError>>(
            self.config.stream_buffer_capacity.max(1),
        );

        let stream_span = tracing::info_span!(
            parent: None,
            "acp_stream",
            session_id = %target_id,
        );

        stream_span.follows_from(tracing::Span::current());

        tokio::spawn(
            async move {
                let notif_tx = tx.clone();
                let error_tx = tx.clone();

                tracing::debug!("ACP session stream started");

                let result = Client
                    .v1()
                    .on_receive_notification(
                        async move |notification: SessionNotification, _cx| {
                            if notification.session_id != filter_id {
                                return Ok(());
                            }

                            let _ = notif_tx
                                .send(Ok(AgentStreamMessage::Event {
                                    update: notification.update.into(),
                                }))
                                .await;

                            Ok(())
                        },
                        agent_client_protocol::on_receive_notification!(),
                    )
                    .connect_with(peer, async move |cx: ConnectionTo<Agent>| {
                        initialize(&cx).await?;

                        let load = LoadSessionRequest::new(target_id, PathBuf::from("/"));

                        cx.send_request(load).block_task().await?;

                        if tx
                            .send(Ok(AgentStreamMessage::ReplayComplete))
                            .await
                            .is_err()
                        {
                            return Ok(());
                        }

                        tx.closed().await;

                        Ok(())
                    })
                    .await;

                if let Err(error) = result {
                    tracing::warn!(%error, "ACP session stream failed");

                    let _ = error_tx.send(Err(AcpClientError::from(error))).await;
                } else {
                    tracing::debug!("ACP session stream closed");
                }
            }
            .instrument(stream_span),
        );

        Ok(Box::pin(ReceiverStream::new(rx)))
    }
}

impl From<agent_client_protocol::Error> for AcpClientError {
    fn from(error: agent_client_protocol::Error) -> Self {
        match error.code {
            ErrorCode::AUTH_REQUIRED => Self::Unauthorized(error.into()),
            ErrorCode::RESOURCE_NOT_FOUND => Self::SessionNotFound(error.into()),
            ErrorCode::PARSE_ERROR
            | ErrorCode::INVALID_REQUEST
            | ErrorCode::METHOD_NOT_FOUND
            | ErrorCode::INVALID_PARAMS => Self::Protocol(error.into()),
            _ => Self::Unavailable(error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use agent_client_protocol::{
        Error,
        v1::schema::{PermissionOption, PermissionOptionId, ToolCallUpdate},
    };

    use super::*;

    #[test]
    fn classifies_acp_error_codes_and_retryability() {
        let auth = AcpClientError::from(Error::auth_required());

        assert!(matches!(auth, AcpClientError::Unauthorized(_)));
        assert!(!auth.is_retryable());

        let missing = AcpClientError::from(Error::new(ErrorCode::RESOURCE_NOT_FOUND, "not found"));

        assert!(matches!(missing, AcpClientError::SessionNotFound(_)));
        assert!(!missing.is_retryable());

        let invalid = AcpClientError::from(Error::invalid_params());

        assert!(matches!(invalid, AcpClientError::Protocol(_)));
        assert!(!invalid.is_retryable());

        let internal = AcpClientError::from(Error::internal_error());

        assert!(matches!(internal, AcpClientError::Unavailable(_)));
        assert!(internal.is_retryable());
    }

    #[test]
    fn permission_policy_selects_narrowest_matching_option() {
        let request = RequestPermissionRequest::new(
            SessionId::new("sess-1"),
            ToolCallUpdate::new("call-1", Default::default()),
            vec![
                PermissionOption::new("allow-always", "Always", PermissionOptionKind::AllowAlways),
                PermissionOption::new("allow-once", "Once", PermissionOptionKind::AllowOnce),
                PermissionOption::new("reject-always", "Never", PermissionOptionKind::RejectAlways),
                PermissionOption::new("reject-once", "Deny", PermissionOptionKind::RejectOnce),
            ],
        );

        assert_eq!(
            PermissionPolicy::AutoApprove.respond(&request).outcome,
            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(
                PermissionOptionId::new("allow-once")
            ))
        );

        assert_eq!(
            PermissionPolicy::AutoDecline.respond(&request).outcome,
            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(
                PermissionOptionId::new("reject-once")
            ))
        );

        let empty = RequestPermissionRequest::new(
            SessionId::new("sess-1"),
            ToolCallUpdate::new("call-1", Default::default()),
            vec![],
        );

        assert_eq!(
            PermissionPolicy::AutoApprove.respond(&empty).outcome,
            RequestPermissionOutcome::Cancelled
        );
    }
}
