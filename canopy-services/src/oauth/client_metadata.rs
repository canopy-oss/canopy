use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use openidconnect::reqwest::{
    self,
    dns::{Addrs, Name, Resolve, Resolving},
};

use super::{ClientIdUrl, ClientMetadata, ClientMetadataResolver, OAuthError};

const MAX_METADATA_BYTES: usize = 64 * 1024;
const METADATA_FETCH_TIMEOUT: Duration = Duration::from_secs(5);
const METADATA_CACHE_TTL: Duration = Duration::from_secs(300);
const METADATA_CACHE_MAX_ENTRIES: usize = 256;

struct CachedMetadata {
    metadata: ClientMetadata,
    expires_at: Instant,
}

struct ValidatedDnsResolver {
    allow_insecure_loopback: bool,
}

impl Resolve for ValidatedDnsResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        let allow_insecure_loopback = self.allow_insecure_loopback;

        Box::pin(async move {
            let addresses: Vec<SocketAddr> =
                tokio::net::lookup_host((host.as_str(), 0)).await?.collect();

            if addresses.is_empty() {
                return Err(std::io::Error::other("no DNS records found").into());
            }

            // Reject private, loopback, link-local, and special-use IPs unless loopback dev mode is enabled.
            let loopback_allowed = allow_insecure_loopback
                && matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]");

            if !loopback_allowed {
                for addr in &addresses {
                    if is_disallowed_ip(addr.ip()) {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "resolved address is disallowed",
                        )
                        .into());
                    }
                }
            }

            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}

/// Fetches and validates Client ID Metadata Documents over HTTP(S) using a shared HTTP
/// client with connect-time SSRF DNS filtering, streaming size bounds, and TTL caching.
pub struct HttpClientMetadataResolver {
    client: reqwest::Client,
    allow_insecure_loopback: bool,
    cache: Mutex<HashMap<String, CachedMetadata>>,
}

impl HttpClientMetadataResolver {
    pub fn new(allow_insecure_loopback: bool) -> Result<Self, OAuthError> {
        let dns = Arc::new(ValidatedDnsResolver {
            allow_insecure_loopback,
        });

        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(METADATA_FETCH_TIMEOUT)
            .pool_max_idle_per_host(4)
            .user_agent("Canopy-OAuth-Server/1.0")
            .dns_resolver(dns)
            .build()
            .map_err(|_| OAuthError::InvalidConfiguration)?;

        Ok(Self {
            client,
            allow_insecure_loopback,
            cache: Mutex::new(HashMap::new()),
        })
    }

    fn cached(&self, client_id: &str) -> Option<ClientMetadata> {
        let now = Instant::now();
        let mut guard = self.cache.lock().ok()?;

        if let Some(entry) = guard.get(client_id) {
            if entry.expires_at > now {
                return Some(entry.metadata.clone());
            }

            guard.remove(client_id);
        }

        None
    }

    fn store_cache(&self, client_id: String, metadata: ClientMetadata) {
        let now = Instant::now();

        let Ok(mut guard) = self.cache.lock() else {
            return;
        };

        guard.retain(|_, entry| entry.expires_at > now);

        if guard.len() >= METADATA_CACHE_MAX_ENTRIES
            && let Some(oldest_key) = guard
                .iter()
                .min_by_key(|(_, entry)| entry.expires_at)
                .map(|(key, _)| key.clone())
        {
            guard.remove(&oldest_key);
        }

        guard.insert(
            client_id,
            CachedMetadata {
                metadata,
                expires_at: now + METADATA_CACHE_TTL,
            },
        );
    }
}

#[async_trait]
impl ClientMetadataResolver for HttpClientMetadataResolver {
    async fn resolve(&self, client_id: &str) -> Result<ClientMetadata, OAuthError> {
        let url = ClientIdUrl::parse_with_loopback(client_id, self.allow_insecure_loopback)?;

        if let Some(metadata) = self.cached(client_id) {
            return Ok(metadata);
        }

        let mut response = self
            .client
            .get(url.as_str())
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|_| OAuthError::ClientMetadataFetchFailed)?;

        if response.status() != reqwest::StatusCode::OK {
            return Err(OAuthError::ClientMetadataFetchFailed);
        }

        // Require an `application/json` media type (ignoring parameters such as charset).
        let is_json = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|content_type| {
                content_type
                    .split(';')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .eq_ignore_ascii_case("application/json")
            });

        if !is_json {
            return Err(OAuthError::InvalidClientMetadata);
        }

        if let Some(len) = response.content_length()
            && len as usize > MAX_METADATA_BYTES
        {
            return Err(OAuthError::InvalidClientMetadata);
        }

        let mut buffer = Vec::new();

        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| OAuthError::ClientMetadataFetchFailed)?
        {
            if buffer.len().saturating_add(chunk.len()) > MAX_METADATA_BYTES {
                return Err(OAuthError::InvalidClientMetadata);
            }

            buffer.extend_from_slice(&chunk);
        }

        let metadata: ClientMetadata =
            serde_json::from_slice(&buffer).map_err(|_| OAuthError::InvalidClientMetadata)?;

        metadata.validate(client_id)?;

        self.store_cache(client_id.to_owned(), metadata.clone());

        Ok(metadata)
    }
}

fn is_disallowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_disallowed_ipv4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_disallowed_ipv4(v4);
            }

            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

fn is_disallowed_ipv4(ip: Ipv4Addr) -> bool {
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (ip.octets()[0] == 100 && (ip.octets()[1] & 0b1100_0000) == 64)
}
