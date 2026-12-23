use async_trait::async_trait;
use openidconnect::{
    AdditionalProviderMetadata, AsyncHttpClient, IssuerUrl, ProviderMetadata,
    core::{
        CoreAuthDisplay, CoreClaimName, CoreClaimType, CoreClientAuthMethod, CoreGrantType,
        CoreJsonWebKey, CoreJweContentEncryptionAlgorithm, CoreJweKeyManagementAlgorithm,
        CoreResponseMode, CoreResponseType, CoreSubjectIdentifierType,
    },
};
use serde::{Deserialize, Serialize};

use super::{AuthenticationServiceError, login};

mod moka;

pub use moka::{MokaOidcProviderCache, MokaOidcProviderCacheConfig};

/// Additional OIDC discovery fields required for PKCE and RFC 9207 issuer checks.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PkceProviderMetadata {
    #[serde(default)]
    pub(super) code_challenge_methods_supported: Vec<String>,
    #[serde(default)]
    pub(super) authorization_response_iss_parameter_supported: bool,
}

impl AdditionalProviderMetadata for PkceProviderMetadata {}

pub type OidcProviderMetadata = ProviderMetadata<
    PkceProviderMetadata,
    CoreAuthDisplay,
    CoreClientAuthMethod,
    CoreClaimName,
    CoreClaimType,
    CoreGrantType,
    CoreJweContentEncryptionAlgorithm,
    CoreJweKeyManagementAlgorithm,
    CoreJsonWebKey,
    CoreResponseMode,
    CoreResponseType,
    CoreSubjectIdentifierType,
>;

/// Outbound cache port for validated OIDC provider discovery metadata and JWKS.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait OidcProviderCache: Send + Sync {
    /// Returns cached metadata for `issuer`, if present and unexpired.
    async fn get(&self, issuer: &str) -> Option<OidcProviderMetadata>;

    /// Stores validated metadata for `issuer`.
    async fn insert(&self, issuer: String, metadata: OidcProviderMetadata);

    /// Removes any cached metadata for `issuer`.
    async fn invalidate(&self, issuer: &str);
}

pub(super) struct DiscoveredProvider {
    pub metadata: OidcProviderMetadata,
    pub from_cache: bool,
}

pub(super) async fn get_or_discover<C>(
    cache: &dyn OidcProviderCache,
    issuer: &IssuerUrl,
    http_client: &C,
    allow_insecure_loopback: bool,
) -> Result<DiscoveredProvider, AuthenticationServiceError>
where
    C: for<'c> AsyncHttpClient<'c, Future: Send> + Sync,
{
    if let Some(metadata) = cache.get(issuer.as_str()).await {
        return Ok(DiscoveredProvider {
            metadata,
            from_cache: true,
        });
    }

    let metadata = login::discover(issuer.clone(), http_client, allow_insecure_loopback).await?;

    login::validate_provider(&metadata, allow_insecure_loopback)?;

    cache
        .insert(issuer.as_str().to_owned(), metadata.clone())
        .await;

    Ok(DiscoveredProvider {
        metadata,
        from_cache: false,
    })
}

pub(super) async fn refresh<C>(
    cache: &dyn OidcProviderCache,
    issuer: &IssuerUrl,
    http_client: &C,
    allow_insecure_loopback: bool,
) -> Result<OidcProviderMetadata, AuthenticationServiceError>
where
    C: for<'c> AsyncHttpClient<'c, Future: Send> + Sync,
{
    let metadata = login::discover(issuer.clone(), http_client, allow_insecure_loopback).await?;

    login::validate_provider(&metadata, allow_insecure_loopback)?;

    cache
        .insert(issuer.as_str().to_owned(), metadata.clone())
        .await;

    Ok(metadata)
}
