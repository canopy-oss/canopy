use std::num::NonZeroU64;
use std::time::Duration;

use async_trait::async_trait;
use moka::future::Cache;
use serde::{Deserialize, Serialize};

use super::{OidcProviderCache, OidcProviderMetadata};

const DEFAULT_PROVIDER_CACHE_TTL: Duration = Duration::from_secs(300);
const DEFAULT_PROVIDER_CACHE_CAPACITY: NonZeroU64 = NonZeroU64::new(1024).unwrap();

/// Configuration for [`MokaOidcProviderCache`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MokaOidcProviderCacheConfig {
    #[serde(with = "humantime_serde")]
    pub ttl: Duration,
    pub max_capacity: NonZeroU64,
}

impl Default for MokaOidcProviderCacheConfig {
    fn default() -> Self {
        Self {
            ttl: DEFAULT_PROVIDER_CACHE_TTL,
            max_capacity: DEFAULT_PROVIDER_CACHE_CAPACITY,
        }
    }
}

/// In-memory TTL-bounded [`OidcProviderCache`] backed by `moka`.
#[derive(Clone)]
pub struct MokaOidcProviderCache {
    entries: Cache<String, OidcProviderMetadata>,
}

impl MokaOidcProviderCache {
    pub fn new(config: MokaOidcProviderCacheConfig) -> Self {
        let entries = Cache::builder()
            .time_to_live(config.ttl)
            .max_capacity(config.max_capacity.get())
            .build();

        Self { entries }
    }
}

#[async_trait]
impl OidcProviderCache for MokaOidcProviderCache {
    async fn get(&self, issuer: &str) -> Option<OidcProviderMetadata> {
        self.entries.get(issuer).await
    }

    async fn insert(&self, issuer: String, metadata: OidcProviderMetadata) {
        self.entries.insert(issuer, metadata).await;
    }

    async fn invalidate(&self, issuer: &str) {
        self.entries.invalidate(issuer).await;
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn sample_metadata() -> OidcProviderMetadata {
        serde_json::from_value(json!({
            "issuer": "https://idp.example/tenant",
            "authorization_endpoint": "https://idp.example/authorize",
            "token_endpoint": "https://idp.example/token",
            "jwks_uri": "https://idp.example/keys",
            "response_types_supported": ["code"],
            "subject_types_supported": ["public"],
            "id_token_signing_alg_values_supported": ["EdDSA"],
            "code_challenge_methods_supported": ["S256"]
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn stores_reads_invalidates_and_expires_entries() {
        let cache = MokaOidcProviderCache::new(MokaOidcProviderCacheConfig {
            ttl: Duration::from_millis(50),
            ..Default::default()
        });
        let issuer = "https://idp.example/tenant";
        let metadata = sample_metadata();

        assert!(cache.get(issuer).await.is_none());

        cache.insert(issuer.to_owned(), metadata.clone()).await;

        assert_eq!(
            cache.get(issuer).await.unwrap().issuer().as_str(),
            metadata.issuer().as_str()
        );

        cache.invalidate(issuer).await;

        assert!(cache.get(issuer).await.is_none());

        cache.insert(issuer.to_owned(), metadata).await;

        assert!(cache.get(issuer).await.is_some());

        tokio::time::sleep(Duration::from_millis(75)).await;

        assert!(cache.get(issuer).await.is_none());
    }
}
