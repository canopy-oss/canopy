use std::{num::NonZeroU64, time::Duration};

use canopy_server_repositories::users::AgentTransportConfig;
use url::Url;

const DEFAULT_MCP_TOKEN_TTL_SECONDS: u64 = 3600;

/// Transport configuration for an agent user.
#[derive(Clone, PartialEq, Eq)]
pub enum AgentTransport {
    /// Remote ACP agent reachable over HTTP/SSE (`http`/`https`) or WebSocket (`ws`/`wss`).
    AcpHttp {
        endpoint_url: Url,
        bearer_token: Option<String>,
        headers: Vec<(String, String)>,
        mcp_token_ttl_seconds: Option<NonZeroU64>,
    },
    /// Local ACP agent subprocess communicating over standard input/output.
    AcpStdio {
        command: String,
        args: Vec<String>,
        env: Vec<(String, String)>,
        mcp_token_ttl_seconds: Option<NonZeroU64>,
    },
}

impl AgentTransport {
    /// Constructs an [`AgentTransport::AcpHttp`] configuration.
    pub fn acp_http(
        endpoint_url: impl Into<String>,
        bearer_token: Option<String>,
        headers: Vec<(String, String)>,
        mcp_token_ttl_seconds: Option<u64>,
    ) -> Result<Self, InvalidAgentTransport> {
        let parsed = Url::parse(endpoint_url.into().trim())
            .map_err(|_| InvalidAgentTransport::InvalidEndpointUrl)?;

        if !matches!(parsed.scheme(), "http" | "https" | "ws" | "wss") {
            return Err(InvalidAgentTransport::UnsupportedScheme);
        }

        if parsed.host_str().is_none() {
            return Err(InvalidAgentTransport::InvalidEndpointUrl);
        }

        let mcp_token_ttl_seconds = parse_optional_ttl(mcp_token_ttl_seconds)?;

        Ok(Self::AcpHttp {
            endpoint_url: parsed,
            bearer_token,
            headers,
            mcp_token_ttl_seconds,
        })
    }

    /// Constructs an [`AgentTransport::AcpStdio`] configuration.
    pub fn acp_stdio(
        command: impl Into<String>,
        args: Vec<String>,
        env: Vec<(String, String)>,
        mcp_token_ttl_seconds: Option<u64>,
    ) -> Result<Self, InvalidAgentTransport> {
        let command = command.into();
        let trimmed_command = command.trim();

        if trimmed_command.is_empty() {
            return Err(InvalidAgentTransport::EmptyCommand);
        }

        let mcp_token_ttl_seconds = parse_optional_ttl(mcp_token_ttl_seconds)?;

        Ok(Self::AcpStdio {
            command: trimmed_command.to_owned(),
            args,
            env,
            mcp_token_ttl_seconds,
        })
    }

    /// Returns the configured ephemeral MCP token lifetime, or the default (1 hour).
    pub fn mcp_token_ttl(&self) -> Duration {
        let seconds = match self {
            Self::AcpHttp {
                mcp_token_ttl_seconds,
                ..
            }
            | Self::AcpStdio {
                mcp_token_ttl_seconds,
                ..
            } => mcp_token_ttl_seconds
                .map(NonZeroU64::get)
                .unwrap_or(DEFAULT_MCP_TOKEN_TTL_SECONDS),
        };

        Duration::from_secs(seconds)
    }
}

impl std::fmt::Debug for AgentTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AcpHttp {
                endpoint_url,
                bearer_token,
                headers,
                mcp_token_ttl_seconds,
            } => f
                .debug_struct("AcpHttp")
                .field("endpoint_url", &endpoint_url.as_str())
                .field("has_bearer_token", &bearer_token.is_some())
                .field("header_count", &headers.len())
                .field("mcp_token_ttl_seconds", mcp_token_ttl_seconds)
                .finish(),
            Self::AcpStdio {
                command,
                args,
                env,
                mcp_token_ttl_seconds,
            } => f
                .debug_struct("AcpStdio")
                .field("command", command)
                .field("arg_count", &args.len())
                .field("env_count", &env.len())
                .field("mcp_token_ttl_seconds", mcp_token_ttl_seconds)
                .finish(),
        }
    }
}

/// Validation error for an [`AgentTransport`] configuration or policy check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InvalidAgentTransport {
    #[error("agent endpoint URL is invalid")]
    InvalidEndpointUrl,
    #[error("agent endpoint URL must use http, https, ws, or wss")]
    UnsupportedScheme,
    #[error("agent stdio command must not be empty")]
    EmptyCommand,
    #[error("agent MCP token TTL must be greater than zero")]
    InvalidMcpTokenTtl,
    #[error("agent stdio transport is disabled on this server")]
    StdioNotAllowed,
    #[error("agent endpoint URL must use https or wss")]
    InsecureEndpointNotAllowed,
    #[error("agent endpoint host is not permitted")]
    DisallowedEndpointHost,
}

fn parse_optional_ttl(raw: Option<u64>) -> Result<Option<NonZeroU64>, InvalidAgentTransport> {
    raw.map(|value| NonZeroU64::new(value).ok_or(InvalidAgentTransport::InvalidMcpTokenTtl))
        .transpose()
}

impl From<&AgentTransport> for canopy_acp::AcpEndpoint {
    fn from(value: &AgentTransport) -> Self {
        match value {
            AgentTransport::AcpHttp {
                endpoint_url,
                bearer_token,
                headers,
                ..
            } => Self::Http {
                endpoint_url: endpoint_url.clone(),
                bearer_token: bearer_token.clone(),
                headers: headers.clone(),
            },
            AgentTransport::AcpStdio {
                command, args, env, ..
            } => Self::Stdio {
                command: command.clone(),
                args: args.clone(),
                env: env.clone(),
            },
        }
    }
}

impl TryFrom<AgentTransportConfig> for AgentTransport {
    type Error = InvalidAgentTransport;

    fn try_from(value: AgentTransportConfig) -> Result<Self, Self::Error> {
        match value {
            AgentTransportConfig::AcpHttp {
                endpoint_url,
                bearer_token,
                headers,
                mcp_token_ttl_seconds,
            } => Self::acp_http(endpoint_url, bearer_token, headers, mcp_token_ttl_seconds),
            AgentTransportConfig::AcpStdio {
                command,
                args,
                env,
                mcp_token_ttl_seconds,
            } => Self::acp_stdio(command, args, env, mcp_token_ttl_seconds),
        }
    }
}

impl From<AgentTransport> for AgentTransportConfig {
    fn from(value: AgentTransport) -> Self {
        match value {
            AgentTransport::AcpHttp {
                endpoint_url,
                bearer_token,
                headers,
                mcp_token_ttl_seconds,
            } => Self::AcpHttp {
                endpoint_url: endpoint_url.into(),
                bearer_token,
                headers,
                mcp_token_ttl_seconds: mcp_token_ttl_seconds.map(NonZeroU64::get),
            },
            AgentTransport::AcpStdio {
                command,
                args,
                env,
                mcp_token_ttl_seconds,
            } => Self::AcpStdio {
                command,
                args,
                env,
                mcp_token_ttl_seconds: mcp_token_ttl_seconds.map(NonZeroU64::get),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constructs_http_and_stdio_transports() {
        let http = AgentTransport::acp_http(
            "https://acp.example.test/v1",
            Some("secret-token".into()),
            vec![("X-Custom".into(), "val".into())],
            Some(900),
        )
        .unwrap();

        assert_eq!(http.mcp_token_ttl(), Duration::from_secs(900));
        assert!(!format!("{http:?}").contains("secret-token"));

        let stdio = AgentTransport::acp_stdio(
            "my-agent",
            vec!["--stdio".into()],
            vec![("API_KEY".into(), "secret".into())],
            None,
        )
        .unwrap();

        assert_eq!(stdio.mcp_token_ttl(), Duration::from_secs(3600));
        assert!(!format!("{stdio:?}").contains("secret"));
    }

    #[test]
    fn rejects_invalid_url_ttl_or_empty_command() {
        assert_eq!(
            AgentTransport::acp_http("not a url", None, vec![], None),
            Err(InvalidAgentTransport::InvalidEndpointUrl)
        );

        assert_eq!(
            AgentTransport::acp_http("ftp://acp.example.test", None, vec![], None),
            Err(InvalidAgentTransport::UnsupportedScheme)
        );

        assert_eq!(
            AgentTransport::acp_http("https://acp.example.test", None, vec![], Some(0)),
            Err(InvalidAgentTransport::InvalidMcpTokenTtl)
        );

        assert_eq!(
            AgentTransport::acp_stdio("   ", vec![], vec![], None),
            Err(InvalidAgentTransport::EmptyCommand)
        );
    }
}
