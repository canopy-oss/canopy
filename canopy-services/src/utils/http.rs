use std::{
    net::{IpAddr, SocketAddr},
    ops::Deref,
    sync::Arc,
    time::Duration,
};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_POOL_MAX_IDLE_PER_HOST: usize = 4;
const DEFAULT_USER_AGENT: &str = "Canopy/1.0";

#[derive(Debug, thiserror::Error)]
pub enum HttpClientError {
    #[error("invalid HTTP client configuration: {0}")]
    InvalidConfiguration(#[source] anyhow::Error),
}

/// Configuration for [`CanopyHttpClient`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpConfig {
    pub timeout: Duration,
    pub allow_insecure_loopback: bool,
    pub follow_redirects: bool,
    pub pool_max_idle_per_host: usize,
    pub user_agent: String,
    pub root_certificates_der: Vec<Vec<u8>>,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_TIMEOUT,
            allow_insecure_loopback: false,
            follow_redirects: false,
            pool_max_idle_per_host: DEFAULT_POOL_MAX_IDLE_PER_HOST,
            user_agent: DEFAULT_USER_AGENT.to_owned(),
            root_certificates_der: Vec::new(),
        }
    }
}

impl HttpConfig {
    pub fn builder() -> HttpConfigBuilder {
        HttpConfigBuilder {
            config: Self::default(),
        }
    }
}

/// Builder for [`HttpConfig`].
#[derive(Clone, Debug, Default)]
pub struct HttpConfigBuilder {
    config: HttpConfig,
}

impl HttpConfigBuilder {
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.config.timeout = timeout;
        self
    }

    pub fn allow_insecure_loopback(mut self, allow: bool) -> Self {
        self.config.allow_insecure_loopback = allow;
        self
    }

    pub fn follow_redirects(mut self, follow: bool) -> Self {
        self.config.follow_redirects = follow;
        self
    }

    pub fn pool_max_idle_per_host(mut self, max: usize) -> Self {
        self.config.pool_max_idle_per_host = max;
        self
    }

    pub fn user_agent(mut self, user_agent: impl Into<String>) -> Self {
        self.config.user_agent = user_agent.into();
        self
    }

    pub fn root_certificate_der(mut self, cert_der: impl Into<Vec<u8>>) -> Self {
        self.config.root_certificates_der.push(cert_der.into());
        self
    }

    pub fn build(self) -> HttpConfig {
        self.config
    }
}

/// Outbound HTTP client configured with SSRF-filtering DNS resolution and explicit redirect policy.
#[derive(Clone, Debug)]
pub struct CanopyHttpClient {
    inner: reqwest::Client,
    allow_insecure_loopback: bool,
}

impl CanopyHttpClient {
    pub fn new(config: HttpConfig) -> Result<Self, HttpClientError> {
        let allow_insecure_loopback = config.allow_insecure_loopback;
        let dns = Arc::new(ValidatedDnsResolver::new(allow_insecure_loopback));

        let redirect_policy = if config.follow_redirects {
            reqwest::redirect::Policy::default()
        } else {
            reqwest::redirect::Policy::none()
        };

        let mut builder = reqwest::Client::builder()
            .redirect(redirect_policy)
            .timeout(config.timeout)
            .pool_max_idle_per_host(config.pool_max_idle_per_host)
            .user_agent(config.user_agent)
            .dns_resolver(dns);

        for cert_der in &config.root_certificates_der {
            let cert = reqwest::Certificate::from_der(cert_der)
                .map_err(|err| HttpClientError::InvalidConfiguration(err.into()))?;

            builder = builder.add_root_certificate(cert);
        }

        let inner = builder
            .build()
            .map_err(|err| HttpClientError::InvalidConfiguration(err.into()))?;

        Ok(Self {
            inner,
            allow_insecure_loopback,
        })
    }

    pub fn allows_insecure_loopback(&self) -> bool {
        self.allow_insecure_loopback
    }
}

impl Deref for CanopyHttpClient {
    type Target = reqwest::Client;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

/// DNS resolver that rejects private, loopback, link-local, and special-use IP addresses
/// unless loopback is explicitly permitted for local development.
#[derive(Clone, Copy, Debug)]
pub struct ValidatedDnsResolver {
    allow_insecure_loopback: bool,
}

impl ValidatedDnsResolver {
    pub fn new(allow_insecure_loopback: bool) -> Self {
        Self {
            allow_insecure_loopback,
        }
    }

    pub fn is_disallowed_ip(&self, host: &str, ip: IpAddr) -> bool {
        let ip = match ip {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
            v4 => v4,
        };

        if self.allow_insecure_loopback
            && ip.is_loopback()
            && matches!(host, "localhost" | "127.0.0.1" | "[::1]")
        {
            return false;
        }

        match ip {
            IpAddr::V4(v4) => {
                v4.is_private()
                    || v4.is_loopback()
                    || v4.is_link_local()
                    || v4.is_broadcast()
                    || v4.is_documentation()
                    || v4.is_unspecified()
                    || v4.is_multicast()
                    || (v4.octets()[0] == 100 && (v4.octets()[1] & 0b1100_0000) == 64)
            }
            IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_multicast()
                    || (v6.segments()[0] & 0xfe00) == 0xfc00
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
            }
        }
    }
}

impl Resolve for ValidatedDnsResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        let resolver = *self;

        Box::pin(async move {
            let addresses: Vec<SocketAddr> =
                tokio::net::lookup_host((host.as_str(), 0)).await?.collect();

            if addresses.is_empty() {
                return Err(std::io::Error::other("no DNS records found").into());
            }

            if addresses
                .iter()
                .any(|addr| resolver.is_disallowed_ip(&host, addr.ip()))
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "resolved address is disallowed",
                )
                .into());
            }

            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(value: &str) -> IpAddr {
        value.parse().unwrap()
    }

    #[test]
    fn http_config_builder_applies_overrides() {
        let config = HttpConfig::builder()
            .timeout(Duration::from_secs(15))
            .allow_insecure_loopback(true)
            .follow_redirects(true)
            .pool_max_idle_per_host(8)
            .user_agent("TestAgent/1.0")
            .root_certificate_der(vec![1, 2, 3])
            .build();

        assert_eq!(config.timeout, Duration::from_secs(15));
        assert!(config.allow_insecure_loopback);
        assert!(config.follow_redirects);
        assert_eq!(config.pool_max_idle_per_host, 8);
        assert_eq!(config.user_agent, "TestAgent/1.0");
        assert_eq!(config.root_certificates_der, vec![vec![1, 2, 3]]);
    }

    #[test]
    fn canopy_http_client_rejects_invalid_root_certificate() {
        let config = HttpConfig::builder()
            .root_certificate_der(b"not-a-valid-der-cert".to_vec())
            .build();

        assert!(matches!(
            CanopyHttpClient::new(config),
            Err(HttpClientError::InvalidConfiguration(_))
        ));
    }

    #[test]
    fn allows_public_ipv4_and_ipv6_addresses() {
        let resolver = ValidatedDnsResolver::new(false);

        for addr in [
            "1.1.1.1",
            "8.8.8.8",
            "93.184.216.34",
            "2606:2800:220:1:248:1893:25c8:1946",
            "::ffff:93.184.216.34",
        ] {
            assert!(
                !resolver.is_disallowed_ip("example.com", ip(addr)),
                "{addr} should be allowed"
            );
        }
    }

    #[test]
    fn rejects_private_loopback_link_local_and_special_use_addresses() {
        let resolver = ValidatedDnsResolver::new(false);

        for addr in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "255.255.255.255",
            "192.0.2.1",
            "::1",
            "::",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "::ffff:10.0.0.1",
        ] {
            assert!(
                resolver.is_disallowed_ip("example.com", ip(addr)),
                "{addr} should be disallowed"
            );
        }
    }

    #[test]
    fn allow_insecure_loopback_only_permits_loopback_hosts_and_ips() {
        let resolver = ValidatedDnsResolver::new(true);

        for (host, addr) in [
            ("localhost", "127.0.0.1"),
            ("localhost", "::1"),
            ("127.0.0.1", "127.0.0.1"),
            ("[::1]", "::1"),
            ("localhost", "::ffff:127.0.0.1"),
        ] {
            assert!(
                !resolver.is_disallowed_ip(host, ip(addr)),
                "{host} -> {addr} should be allowed in loopback dev mode"
            );
        }

        // Non-loopback hostnames resolving to loopback remain blocked.
        assert!(resolver.is_disallowed_ip("evil.example", ip("127.0.0.1")));
        assert!(resolver.is_disallowed_ip("evil.example", ip("::1")));

        // Private/metadata IPs remain blocked even for localhost.
        assert!(resolver.is_disallowed_ip("localhost", ip("10.0.0.1")));
        assert!(resolver.is_disallowed_ip("localhost", ip("169.254.169.254")));
    }
}
