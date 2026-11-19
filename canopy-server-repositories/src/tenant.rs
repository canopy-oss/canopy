use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::plugin_instance::PluginInstanceId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TenantId(Uuid);

impl From<Uuid> for TenantId {
    fn from(value: Uuid) -> Self {
        Self(value)
    }
}

impl From<TenantId> for Uuid {
    fn from(value: TenantId) -> Self {
        value.0
    }
}

impl std::str::FromStr for TenantId {
    type Err = uuid::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.parse::<Uuid>().map(Into::into)
    }
}

impl std::fmt::Display for TenantId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TenantOidcConfig {
    pub issuer_url: String,
    pub client_id: String,
    pub client_secret: String,
    /// Registered callback URI, managed by a trusted administrator.
    pub redirect_uri: String,
    /// None permits the provider's existing SSO session; zero requires reauthentication.
    #[serde(default)]
    pub max_age_seconds: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AuthConfig {
    Disabled,
    Oidc(TenantOidcConfig),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tenant {
    pub id: TenantId,
    pub slug: TenantSlug,
    pub auth: AuthConfig,
    pub root_plugin_instance: Option<PluginInstanceId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewTenant {
    pub slug: TenantSlug,
    pub auth: AuthConfig,
}

#[derive(Debug, thiserror::Error)]
pub enum TenantRepositoryError {
    #[error("tenant slug is already in use")]
    SlugConflict,
    #[error("engine error: {0}")]
    EngineError(anyhow::Error),
}

/// Canonical, case-insensitive UI identifier. Construction validates a DNS-style label.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TenantSlug(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid tenant slug")]
pub struct TenantSlugError;

impl TryFrom<String> for TenantSlug {
    type Error = TenantSlugError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let slug = value.to_ascii_lowercase();

        if slug.is_empty()
            || slug.len() > 63
            || slug.starts_with('-')
            || slug.ends_with('-')
            || !slug
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return Err(TenantSlugError);
        }

        Ok(Self(slug))
    }
}

impl std::str::FromStr for TenantSlug {
    type Err = TenantSlugError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.to_owned().try_into()
    }
}

impl AsRef<str> for TenantSlug {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for TenantSlug {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl From<TenantSlug> for String {
    fn from(slug: TenantSlug) -> Self {
        slug.0
    }
}

#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait TenantRepository: Send + Sync {
    async fn create(&self, new_tenant: NewTenant) -> Result<Tenant, TenantRepositoryError>;

    async fn get(&self, id: TenantId) -> Result<Option<Tenant>, TenantRepositoryError>;

    async fn get_by_slug(&self, slug: &TenantSlug)
    -> Result<Option<Tenant>, TenantRepositoryError>;

    async fn update_auth_config(
        &self,
        id: TenantId,
        auth: AuthConfig,
    ) -> Result<Tenant, TenantRepositoryError>;

    /// Sets the tenant's root plugin instance. Pass `None` to clear it.
    async fn set_root_plugin_instance(
        &self,
        id: TenantId,
        root_plugin_instance: Option<PluginInstanceId>,
    ) -> Result<Tenant, TenantRepositoryError>;

    async fn delete(&self, id: TenantId) -> Result<Option<Tenant>, TenantRepositoryError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tenant_slug_normalizes_and_roundtrips_valid_labels() {
        for (input, expected) in [
            ("ACME", "acme"),
            ("acme-42", "acme-42"),
            ("a", "a"),
            ("1", "1"),
            ("acme--corp", "acme--corp"),
        ] {
            let slug = TenantSlug::try_from(input.to_owned()).unwrap();

            assert_eq!(slug.as_ref(), expected);
            assert_eq!(slug.to_string(), expected);
            assert_eq!(String::from(slug), expected);
        }
        assert!(TenantSlug::try_from("a".repeat(63)).is_ok());
    }

    #[test]
    fn tenant_slug_rejects_invalid_labels() {
        for value in [
            "",
            "-acme",
            "acme-",
            "acme corp",
            " acme",
            "acme ",
            "acme.example",
            "acme/other",
            "acme_1",
            "café",
        ] {
            assert_eq!(
                TenantSlug::try_from(value.to_owned()),
                Err(TenantSlugError),
                "{value}"
            );
        }
        assert_eq!(TenantSlug::try_from("a".repeat(64)), Err(TenantSlugError));
    }

    #[test]
    fn serde_uses_a_string_and_validates_deserialization() {
        let slug: TenantSlug = serde_json::from_str("\"ACME\"").unwrap();

        assert_eq!(serde_json::to_string(&slug).unwrap(), "\"acme\"");
        assert!(serde_json::from_str::<TenantSlug>("\"invalid slug\"").is_err());
    }
}
