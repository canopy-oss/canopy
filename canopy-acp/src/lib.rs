//! Agent Client Protocol (ACP) client port and optional SDK implementation.

use std::pin::Pin;

pub use agent_client_protocol_schema::v1::{
    ContentBlock, HttpHeader, McpServer, McpServerHttp, SessionId, SessionUpdate,
};
use async_trait::async_trait;
use futures::stream::Stream;
use serde::{Deserialize, Serialize};
use url::Url;

#[cfg(feature = "sdk")]
mod sdk;

#[cfg(feature = "sdk")]
pub use sdk::{AcpClientConfig, AcpSdkClient, PermissionPolicy};

/// Outbound ACP endpoint configuration.
#[derive(Clone, PartialEq, Eq)]
pub enum AcpEndpoint {
    Http {
        endpoint_url: Url,
        bearer_token: Option<String>,
        headers: Vec<(String, String)>,
    },
    Stdio {
        command: String,
        args: Vec<String>,
        env: Vec<(String, String)>,
    },
}

impl std::fmt::Debug for AcpEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Http {
                endpoint_url,
                bearer_token,
                headers,
            } => f
                .debug_struct("AcpEndpoint::Http")
                .field("endpoint_url", &endpoint_url.as_str())
                .field("has_bearer_token", &bearer_token.is_some())
                .field("header_count", &headers.len())
                .finish(),
            Self::Stdio { command, args, env } => f
                .debug_struct("AcpEndpoint::Stdio")
                .field("command", command)
                .field("arg_count", &args.len())
                .field("env_count", &env.len())
                .finish(),
        }
    }
}

/// Frame delivered over a live agent event stream.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentStreamMessage {
    Event { update: Box<SessionUpdate> },
    ReplayComplete,
    Error { message: String },
}

/// Stream of agent session messages replaying history followed by live updates.
pub type AgentEventStream =
    Pin<Box<dyn Stream<Item = Result<AgentStreamMessage, AcpClientError>> + Send>>;

/// Error returned by an [`AcpClient`] implementation.
#[derive(Debug, thiserror::Error)]
pub enum AcpClientError {
    #[error("invalid acp endpoint configuration: {0}")]
    InvalidEndpoint(#[source] anyhow::Error),
    #[error("remote acp session not found: {0}")]
    SessionNotFound(#[source] anyhow::Error),
    #[error("acp agent rejected authentication: {0}")]
    Unauthorized(#[source] anyhow::Error),
    #[error("acp agent unavailable: {0}")]
    Unavailable(#[source] anyhow::Error),
    #[error("acp protocol error: {0}")]
    Protocol(#[source] anyhow::Error),
}

impl AcpClientError {
    /// Returns whether the error represents a transient failure that may succeed on retry.
    pub fn is_retryable(&self) -> bool {
        matches!(self, Self::Unavailable(_))
    }
}

/// Outbound port for communicating with ACP agents.
#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait AcpClient: Send + Sync {
    /// Creates a new remote ACP session and returns the agent-assigned session identifier.
    async fn new_session(
        &self,
        endpoint: &AcpEndpoint,
        mcp_servers: Vec<McpServer>,
    ) -> Result<SessionId, AcpClientError>;

    /// Creates a new remote ACP session and runs the initial prompt on the same connection.
    async fn new_session_and_prompt(
        &self,
        endpoint: &AcpEndpoint,
        mcp_servers: Vec<McpServer>,
        prompt: Vec<ContentBlock>,
    ) -> Result<SessionId, AcpClientError>;

    /// Sends a prompt to an existing remote ACP session.
    async fn prompt(
        &self,
        endpoint: &AcpEndpoint,
        session_id: &SessionId,
        mcp_servers: Vec<McpServer>,
        prompt: Vec<ContentBlock>,
    ) -> Result<(), AcpClientError>;

    /// Cancels in-progress work on a remote ACP session.
    async fn cancel(
        &self,
        endpoint: &AcpEndpoint,
        session_id: &SessionId,
    ) -> Result<(), AcpClientError>;

    /// Loads the current transcript snapshot for a remote ACP session.
    async fn get_transcript(
        &self,
        endpoint: &AcpEndpoint,
        session_id: &SessionId,
    ) -> Result<Vec<SessionUpdate>, AcpClientError>;

    /// Replays session history and attaches a live stream of subsequent updates.
    async fn stream_session(
        &self,
        endpoint: &AcpEndpoint,
        session_id: &SessionId,
    ) -> Result<AgentEventStream, AcpClientError>;
}
