use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use url::Host;

use crate::{authn::oauth::PublicOrigin, utils::http::ValidatedDnsResolver};

use super::{AgentTransport, InvalidAgentTransport};

/// Policy governing permitted agent transport configurations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentTransportPolicy {
    pub allow_insecure_loopback: bool,
    pub allow_stdio: bool,
}

impl AgentTransportPolicy {
    /// Validates an [`AgentTransport`] against TLS, private-network, and stdio policy.
    pub fn validate(&self, transport: &AgentTransport) -> Result<(), InvalidAgentTransport> {
        let endpoint_url = match transport {
            AgentTransport::AcpHttp { endpoint_url, .. } => endpoint_url,
            AgentTransport::AcpStdio { .. } => {
                if !self.allow_stdio {
                    return Err(InvalidAgentTransport::StdioNotAllowed);
                }

                return Ok(());
            }
        };

        let is_tls = matches!(endpoint_url.scheme(), "https" | "wss");
        let is_plain = matches!(endpoint_url.scheme(), "http" | "ws");

        if !is_tls && !is_plain {
            return Err(InvalidAgentTransport::UnsupportedScheme);
        }

        let Some(host) = endpoint_url.host() else {
            return Err(InvalidAgentTransport::InvalidEndpointUrl);
        };

        let is_loopback = match host {
            Host::Domain(domain) => domain.eq_ignore_ascii_case("localhost"),
            Host::Ipv4(ip) => ip.is_loopback(),
            Host::Ipv6(ip) => ip.is_loopback(),
        };

        if is_plain && !(self.allow_insecure_loopback && is_loopback) {
            return Err(InvalidAgentTransport::InsecureEndpointNotAllowed);
        }

        let ip = match host {
            Host::Ipv4(v4) => Some(IpAddr::V4(v4)),
            Host::Ipv6(v6) => Some(IpAddr::V6(v6)),
            Host::Domain(_) => None,
        };

        if let Some(ip) = ip {
            let host_str = endpoint_url.host_str().unwrap_or_default();
            let resolver = ValidatedDnsResolver::new(self.allow_insecure_loopback);

            if resolver.is_disallowed_ip(host_str, ip) {
                return Err(InvalidAgentTransport::DisallowedEndpointHost);
            }
        }

        Ok(())
    }
}

/// Validated configuration for [`crate::acp::AcpService`].
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpServiceConfig {
    pub public_origin: PublicOrigin,
    pub transport_policy: AgentTransportPolicy,
}

impl AcpServiceConfig {
    /// Creates a builder for an [`AcpServiceConfig`] rooted at `public_origin`.
    pub fn builder(public_origin: PublicOrigin) -> AcpServiceConfigBuilder {
        AcpServiceConfigBuilder {
            public_origin,
            transport_policy: AgentTransportPolicy::default(),
        }
    }

    /// Returns the server's MCP endpoint URL derived from `public_origin`.
    pub fn mcp_endpoint_url(&self) -> String {
        self.public_origin.join_path("/mcp")
    }
}

/// Builder for [`AcpServiceConfig`].
#[derive(Debug, Clone)]
pub struct AcpServiceConfigBuilder {
    public_origin: PublicOrigin,
    transport_policy: AgentTransportPolicy,
}

impl AcpServiceConfigBuilder {
    /// Sets the [`AgentTransportPolicy`] enforced for agent endpoints and transports.
    #[must_use]
    pub fn transport_policy(mut self, policy: AgentTransportPolicy) -> Self {
        self.transport_policy = policy;

        self
    }

    /// Sets whether plaintext `http`/`ws` loopback endpoints are permitted.
    #[must_use]
    pub fn allow_insecure_loopback(mut self, allow: bool) -> Self {
        self.transport_policy.allow_insecure_loopback = allow;

        self
    }

    /// Sets whether `acp_stdio` subprocess transports are permitted.
    #[must_use]
    pub fn allow_stdio(mut self, allow: bool) -> Self {
        self.transport_policy.allow_stdio = allow;

        self
    }

    /// Constructs an [`AcpServiceConfig`].
    pub fn build(self) -> AcpServiceConfig {
        AcpServiceConfig {
            public_origin: self.public_origin,
            transport_policy: self.transport_policy,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_valid_config_with_defaults_and_overrides() {
        let origin = PublicOrigin::parse("https://canopy.example").unwrap();

        let config = AcpServiceConfig::builder(origin).allow_stdio(true).build();

        assert_eq!(config.mcp_endpoint_url(), "https://canopy.example/mcp");
        assert!(config.transport_policy.allow_stdio);
        assert!(!config.transport_policy.allow_insecure_loopback);
    }

    #[test]
    fn enforces_tls_loopback_and_stdio_policy() {
        let strict = AgentTransportPolicy::default();

        let allow_loopback = AgentTransportPolicy {
            allow_insecure_loopback: true,
            allow_stdio: false,
        };

        let allow_stdio = AgentTransportPolicy {
            allow_insecure_loopback: false,
            allow_stdio: true,
        };

        let https =
            AgentTransport::acp_http("https://agent.example.com/acp", None, vec![], None).unwrap();

        assert!(strict.validate(&https).is_ok());

        let loopback =
            AgentTransport::acp_http("http://127.0.0.1:4100/acp", None, vec![], None).unwrap();

        assert_eq!(
            strict.validate(&loopback),
            Err(InvalidAgentTransport::InsecureEndpointNotAllowed)
        );

        assert!(allow_loopback.validate(&loopback).is_ok());

        let metadata =
            AgentTransport::acp_http("https://169.254.169.254/acp", None, vec![], None).unwrap();

        assert_eq!(
            strict.validate(&metadata),
            Err(InvalidAgentTransport::DisallowedEndpointHost)
        );

        assert_eq!(
            allow_loopback.validate(&metadata),
            Err(InvalidAgentTransport::DisallowedEndpointHost)
        );

        let plain_remote =
            AgentTransport::acp_http("http://agent.example.com/acp", None, vec![], None).unwrap();

        assert_eq!(
            allow_loopback.validate(&plain_remote),
            Err(InvalidAgentTransport::InsecureEndpointNotAllowed)
        );

        let stdio = AgentTransport::acp_stdio("agent-bin", vec![], vec![], None).unwrap();

        assert_eq!(
            strict.validate(&stdio),
            Err(InvalidAgentTransport::StdioNotAllowed)
        );

        assert!(allow_stdio.validate(&stdio).is_ok());
    }
}
