//! Agent Client Protocol (ACP) client port and optional SDK implementation.

use std::pin::Pin;

use async_trait::async_trait;
use canopy_protocol::{AgentEvent, AgentStreamMessage};
use futures::stream::Stream;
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

/// Streamable HTTP MCP server entry passed to an ACP agent when creating or loading a session.
#[derive(Clone, PartialEq, Eq)]
pub struct AcpMcpServer {
    pub name: String,
    pub url: Url,
    pub bearer_token: String,
}

impl std::fmt::Debug for AcpMcpServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AcpMcpServer")
            .field("name", &self.name)
            .field("url", &self.url.as_str())
            .finish_non_exhaustive()
    }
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
        mcp_servers: Vec<AcpMcpServer>,
    ) -> Result<String, AcpClientError>;

    /// Sends a prompt to an existing remote ACP session.
    async fn prompt(
        &self,
        endpoint: &AcpEndpoint,
        remote_session_id: &str,
        mcp_servers: Vec<AcpMcpServer>,
        prompt: &str,
    ) -> Result<(), AcpClientError>;

    /// Cancels in-progress work on a remote ACP session.
    async fn cancel(
        &self,
        endpoint: &AcpEndpoint,
        remote_session_id: &str,
    ) -> Result<(), AcpClientError>;

    /// Loads the current transcript snapshot for a remote ACP session.
    async fn get_transcript(
        &self,
        endpoint: &AcpEndpoint,
        remote_session_id: &str,
    ) -> Result<Vec<AgentEvent>, AcpClientError>;

    /// Replays session history and attaches a live stream of subsequent updates.
    async fn stream_session(
        &self,
        endpoint: &AcpEndpoint,
        remote_session_id: &str,
    ) -> Result<AgentEventStream, AcpClientError>;
}
