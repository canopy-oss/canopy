use std::{collections::BTreeMap, time::Duration};

use oauth_as::{
    CimdPolicy, GrantType, ProtectedResourceConfig, RefreshRotation, RegistrationConfig, ScopeSet,
    ServerConfig,
};

const DEFAULT_PENDING_AUTH_TTL_SECONDS: i64 = 600;
const DEFAULT_AUTH_CODE_TTL_SECONDS: u64 = 60;
const DEFAULT_ACCESS_TOKEN_TTL_SECONDS: u64 = 900;
const DEFAULT_REFRESH_TOKEN_TTL_SECONDS: u64 = 30 * 24 * 60 * 60;

/// Configuration for the OAuth 2.1 authorization server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OAuthConfig {
    pub issuer: String,
    pub allowed_resources: Vec<String>,
    pub resource_scopes: BTreeMap<String, Vec<String>>,
    pub supported_scopes: Vec<String>,
    pub default_scopes: Vec<String>,
    pub allow_insecure_loopback: bool,
    pub pending_authorization_ttl_seconds: i64,
    pub authorization_code_ttl_seconds: u64,
    pub access_token_ttl_seconds: u64,
    pub refresh_token_ttl_seconds: u64,
}

impl OAuthConfig {
    /// Creates a builder for an OAuth configuration rooted at `issuer`.
    pub fn builder(issuer: impl Into<String>) -> OAuthConfigBuilder {
        OAuthConfigBuilder {
            config: Self {
                issuer: issuer.into().trim_end_matches('/').to_owned(),
                allowed_resources: Vec::new(),
                resource_scopes: BTreeMap::new(),
                supported_scopes: Vec::new(),
                default_scopes: Vec::new(),
                allow_insecure_loopback: false,
                pending_authorization_ttl_seconds: DEFAULT_PENDING_AUTH_TTL_SECONDS,
                authorization_code_ttl_seconds: DEFAULT_AUTH_CODE_TTL_SECONDS,
                access_token_ttl_seconds: DEFAULT_ACCESS_TOKEN_TTL_SECONDS,
                refresh_token_ttl_seconds: DEFAULT_REFRESH_TOKEN_TTL_SECONDS,
            },
        }
    }

    /// Returns the first configured allowed resource, used when an authorization request omits
    /// an explicit `resource` indicator.
    pub fn default_resource(&self) -> Option<&str> {
        self.allowed_resources.first().map(String::as_str)
    }

    /// Returns the scopes permitted for `resource`, if configured.
    pub fn scopes_for_resource(&self, resource: &str) -> Option<&[String]> {
        self.resource_scopes.get(resource).map(Vec::as_slice)
    }

    /// Builds the `CimdPolicy` enforced when validating Client ID Metadata Documents.
    pub fn cimd_policy(&self) -> CimdPolicy {
        let mut reg = RegistrationConfig::new();
        reg.allowed_grant_types = vec![GrantType::AuthorizationCode, GrantType::RefreshToken];
        reg.allowed_scopes =
            ScopeSet::parse(&self.supported_scopes.join(" ")).unwrap_or_else(|_| ScopeSet::empty());

        let mut policy = CimdPolicy::new();
        policy.allow_loopback = self.allow_insecure_loopback;
        policy.redirect_uris_same_origin = false;
        policy.registration_bounds = reg;
        policy
    }

    /// Builds the `oauth-as` `ServerConfig` for this deployment.
    pub fn to_server_config(&self) -> ServerConfig {
        let mut config = ServerConfig::new(self.issuer.clone(), format!("{}/device", self.issuer))
            .with_refresh_rotation(RefreshRotation::Rotate);

        config.cimd = Some(Box::new(self.cimd_policy()));

        if !self.supported_scopes.is_empty() {
            config.scopes_supported = Some(self.supported_scopes.clone());
        }

        if !self.allowed_resources.is_empty() {
            config.allowed_resources = Some(
                self.allowed_resources
                    .iter()
                    .map(|resource| resource.as_str().into())
                    .collect::<Vec<Box<str>>>()
                    .into_boxed_slice(),
            );
            config.protected_resources = Some(self.allowed_resources.clone());
        }

        config.authorization_code_ttl = Duration::from_secs(self.authorization_code_ttl_seconds);
        config.access_token_ttl = Duration::from_secs(self.access_token_ttl_seconds);
        config.refresh_token_ttl = Some(Duration::from_secs(self.refresh_token_ttl_seconds));
        config.issue_refresh_tokens = true;

        config
    }

    /// Builds an RFC 9728 protected resource configuration for `resource`.
    pub fn protected_resource_config(
        &self,
        resource: impl Into<String>,
        scopes_supported: Option<Vec<String>>,
    ) -> ProtectedResourceConfig {
        let mut config = ProtectedResourceConfig::new(resource, self.issuer.clone());
        config.scopes_supported = scopes_supported;

        config
    }
}

/// Builder for [`OAuthConfig`].
#[derive(Clone, Debug)]
pub struct OAuthConfigBuilder {
    config: OAuthConfig,
}

impl OAuthConfigBuilder {
    pub fn allowed_resource(mut self, resource: impl Into<String>) -> Self {
        self.config.allowed_resources.push(resource.into());
        self
    }

    pub fn allowed_resources<I, S>(mut self, resources: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.config
            .allowed_resources
            .extend(resources.into_iter().map(Into::into));
        self
    }

    pub fn resource_scopes<I, S>(mut self, resource: impl Into<String>, scopes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let resource = resource.into();

        if !self.config.allowed_resources.contains(&resource) {
            self.config.allowed_resources.push(resource.clone());
        }

        self.config
            .resource_scopes
            .insert(resource, scopes.into_iter().map(Into::into).collect());
        self
    }

    pub fn supported_scope(mut self, scope: impl Into<String>) -> Self {
        self.config.supported_scopes.push(scope.into());
        self
    }

    pub fn supported_scopes<I, S>(mut self, scopes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.config
            .supported_scopes
            .extend(scopes.into_iter().map(Into::into));
        self
    }

    pub fn default_scope(mut self, scope: impl Into<String>) -> Self {
        self.config.default_scopes.push(scope.into());
        self
    }

    pub fn default_scopes<I, S>(mut self, scopes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.config
            .default_scopes
            .extend(scopes.into_iter().map(Into::into));
        self
    }

    pub fn allow_insecure_loopback(mut self, allow: bool) -> Self {
        self.config.allow_insecure_loopback = allow;
        self
    }

    pub fn pending_authorization_ttl_seconds(mut self, seconds: i64) -> Self {
        self.config.pending_authorization_ttl_seconds = seconds;
        self
    }

    pub fn authorization_code_ttl_seconds(mut self, seconds: u64) -> Self {
        self.config.authorization_code_ttl_seconds = seconds;
        self
    }

    pub fn access_token_ttl_seconds(mut self, seconds: u64) -> Self {
        self.config.access_token_ttl_seconds = seconds;
        self
    }

    pub fn refresh_token_ttl_seconds(mut self, seconds: u64) -> Self {
        self.config.refresh_token_ttl_seconds = seconds;
        self
    }

    pub fn build(self) -> OAuthConfig {
        self.config
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_trims_issuer_and_applies_resources_scopes_and_ttls() {
        let config = OAuthConfig::builder("https://canopy.example.com/")
            .allowed_resource("https://canopy.example.com/mcp")
            .allowed_resource("https://canopy.example.com/api")
            .supported_scopes(["mcp:access", "api:read"])
            .default_scope("mcp:access")
            .allow_insecure_loopback(true)
            .access_token_ttl_seconds(1800)
            .build();

        assert_eq!(config.issuer, "https://canopy.example.com");
        assert_eq!(
            config.default_resource(),
            Some("https://canopy.example.com/mcp")
        );
        assert_eq!(config.supported_scopes, vec!["mcp:access", "api:read"]);
        assert_eq!(config.default_scopes, vec!["mcp:access"]);
        assert!(config.allow_insecure_loopback);

        let server_config = config.to_server_config();

        assert_eq!(server_config.issuer, "https://canopy.example.com");
        assert_eq!(server_config.access_token_ttl, Duration::from_secs(1800));
        assert_eq!(
            server_config.scopes_supported,
            Some(vec!["mcp:access".into(), "api:read".into()])
        );
        assert_eq!(
            server_config.protected_resources,
            Some(vec![
                "https://canopy.example.com/mcp".into(),
                "https://canopy.example.com/api".into(),
            ])
        );
    }

    #[test]
    fn protected_resource_config_uses_given_resource_and_scopes() {
        let config = OAuthConfig::builder("https://canopy.example.com").build();

        let prm = config.protected_resource_config(
            "https://canopy.example.com/api",
            Some(vec!["api:read".into()]),
        );

        assert_eq!(prm.resource, "https://canopy.example.com/api");
        assert_eq!(
            prm.authorization_servers,
            vec!["https://canopy.example.com"]
        );
        assert_eq!(prm.scopes_supported, Some(vec!["api:read".into()]));
    }
}
