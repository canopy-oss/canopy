use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use canopy_protocol::PluginName;
pub use canopy_protocol::{GroupId, TenantId};

use crate::{
    plugin::{InstalledPlugin, NewPluginInstance, PluginInstance, PluginInstanceId},
    users::UserId,
};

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
    Passkey,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tenant {
    pub id: TenantId,
    pub slug: TenantSlug,
    pub auth: AuthConfig,
    pub root_plugin_instance: PluginInstanceId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewTenant {
    pub slug: TenantSlug,
    pub auth: AuthConfig,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserGroup {
    pub id: GroupId,
    pub name: String,
    pub users: Vec<UserId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewUserGroup {
    pub name: String,
    pub users: Vec<UserId>,
}

#[derive(Debug, thiserror::Error)]
pub enum TenantRepositoryError {
    #[error("tenant slug is already in use")]
    SlugConflict,
    #[error("tenant, group, or member not found")]
    NotFound,
    #[error("tenant transaction conflicted")]
    TransactionConflict,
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

/// Interactive transaction for creating a tenant with a required initial root plugin instance.
#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait TenantCreationTransaction: Send {
    /// Returns the newly inserted tenant's identifier within this transaction.
    fn tenant_id(&self) -> TenantId;

    /// Returns a server-wide default plugin package by name if present.
    async fn get_default_plugin(
        &mut self,
        name: &PluginName,
    ) -> Result<Option<InstalledPlugin>, TenantRepositoryError>;

    /// Creates a root plugin instance for the new tenant and links it as the tenant's root.
    async fn set_root_plugin_instance(
        &mut self,
        actor_id: UserId,
        instance: NewPluginInstance,
    ) -> Result<PluginInstance, TenantRepositoryError>;

    /// Commits the transaction, failing if no root plugin instance was attached.
    async fn commit(self: Box<Self>) -> Result<Tenant, TenantRepositoryError>;

    /// Rolls back the tenant creation transaction.
    async fn rollback(self: Box<Self>) -> Result<(), TenantRepositoryError>;
}

#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait TenantRepository: Send + Sync {
    /// Begins a transaction and inserts `new_tenant`, requiring a root plugin instance before commit.
    async fn begin_create(
        &self,
        new_tenant: NewTenant,
    ) -> Result<Box<dyn TenantCreationTransaction>, TenantRepositoryError>;

    async fn get(&self, id: TenantId) -> Result<Option<Tenant>, TenantRepositoryError>;

    async fn get_by_slug(&self, slug: &TenantSlug)
    -> Result<Option<Tenant>, TenantRepositoryError>;

    async fn list(&self) -> Result<Vec<Tenant>, TenantRepositoryError>;

    async fn update_auth_config(
        &self,
        id: TenantId,
        auth: AuthConfig,
    ) -> Result<Tenant, TenantRepositoryError>;

    /// Updates the tenant's root plugin instance.
    async fn set_root_plugin_instance(
        &self,
        id: TenantId,
        root_plugin_instance: PluginInstanceId,
    ) -> Result<Tenant, TenantRepositoryError>;

    async fn delete(&self, id: TenantId) -> Result<Option<Tenant>, TenantRepositoryError>;

    async fn create_group(
        &self,
        tenant_id: TenantId,
        actor_id: UserId,
        group: NewUserGroup,
    ) -> Result<UserGroup, TenantRepositoryError>;

    async fn get_group(
        &self,
        tenant_id: TenantId,
        id: GroupId,
    ) -> Result<Option<UserGroup>, TenantRepositoryError>;

    async fn list_groups(
        &self,
        tenant_id: TenantId,
    ) -> Result<Vec<UserGroup>, TenantRepositoryError>;

    async fn update_group(
        &self,
        tenant_id: TenantId,
        id: GroupId,
        group: NewUserGroup,
    ) -> Result<UserGroup, TenantRepositoryError>;

    async fn delete_group(
        &self,
        tenant_id: TenantId,
        id: GroupId,
    ) -> Result<Option<UserGroup>, TenantRepositoryError>;

    /// Returns whether `user_id` belongs to at least one group in `groups` within `tenant_id`.
    async fn is_user_in_any_group(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        groups: &[GroupId],
    ) -> Result<bool, TenantRepositoryError>;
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
