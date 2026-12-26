use std::str::FromStr;

use canopy_protocol::{JsonObject, PluginName};
use canopy_services::{
    authn::oauth::PublicOrigin,
    tenant::{AuthConfig, EnsureTenant, NewTenant, TenantOidcConfig, TenantSlug},
};
use serde::{Deserialize, Serialize};
use url::Url;

use super::plugins::DefaultPluginsConfig;

/// Error returned when parsing a [`HttpUrl`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("expected an http or https URL")]
pub struct InvalidHttpUrl;

/// Validated `http://` or `https://` URL string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct HttpUrl(String);

impl HttpUrl {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for HttpUrl {
    type Error = InvalidHttpUrl;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let parsed = Url::parse(&value).map_err(|_| InvalidHttpUrl)?;

        if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
            return Err(InvalidHttpUrl);
        }

        Ok(Self(value))
    }
}

impl FromStr for HttpUrl {
    type Err = InvalidHttpUrl;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.to_owned().try_into()
    }
}

impl From<HttpUrl> for String {
    fn from(url: HttpUrl) -> Self {
        url.0
    }
}

/// Error returned when parsing a [`NonEmptyText`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("value must not be empty")]
pub struct EmptyTextError;

/// Non-empty configuration text value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct NonEmptyText(String);

impl NonEmptyText {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for NonEmptyText {
    type Error = EmptyTextError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.trim().is_empty() {
            return Err(EmptyTextError);
        }

        Ok(Self(value))
    }
}

impl FromStr for NonEmptyText {
    type Err = EmptyTextError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.to_owned().try_into()
    }
}

impl From<NonEmptyText> for String {
    fn from(value: NonEmptyText) -> Self {
        value.0
    }
}

/// Static tenant configuration ensured during startup migrations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StaticTenantConfig {
    pub slug: TenantSlug,
    pub auth: StaticTenantAuthConfig,
    #[serde(default)]
    pub root_plugin: Option<PluginName>,
    #[serde(default)]
    pub root_plugin_config: Option<JsonObject>,
}

impl StaticTenantConfig {
    /// Resolves the initial root plugin and config for this tenant against server defaults.
    pub fn effective_root_plugin<'a>(
        &'a self,
        defaults: &'a DefaultPluginsConfig,
    ) -> (&'a PluginName, JsonObject) {
        let name = self.root_plugin.as_ref().unwrap_or(&defaults.root);

        let config = self
            .root_plugin_config
            .clone()
            .unwrap_or_else(|| defaults.root_config.clone());

        (name, config)
    }

    /// Converts this static tenant definition into an [`EnsureTenant`] specification.
    pub fn into_ensure_tenant(
        self,
        public_origin: &PublicOrigin,
        defaults: &DefaultPluginsConfig,
    ) -> EnsureTenant {
        let (root_plugin, root_config) = self.effective_root_plugin(defaults);
        let root_plugin = root_plugin.clone();
        let tenant = self.into_new_tenant(public_origin);

        EnsureTenant {
            tenant,
            root_plugin,
            root_config,
        }
    }

    /// Converts this static tenant definition into a [`NewTenant`], defaulting OIDC `redirect_uri`
    /// to `{public_origin}/t/{slug}/api/auth/callback` when omitted.
    pub fn into_new_tenant(self, public_origin: &PublicOrigin) -> NewTenant {
        let slug = self.slug;

        let auth = match self.auth {
            StaticTenantAuthConfig::Disabled => AuthConfig::Disabled,
            StaticTenantAuthConfig::Passkey => AuthConfig::Passkey,
            StaticTenantAuthConfig::Oidc {
                issuer_url,
                client_id,
                client_secret,
                redirect_uri,
                max_age_seconds,
            } => {
                let redirect_uri = redirect_uri.map(String::from).unwrap_or_else(|| {
                    public_origin.join_path(&format!("/t/{slug}/api/auth/callback"))
                });

                AuthConfig::Oidc(TenantOidcConfig {
                    issuer_url: issuer_url.into(),
                    client_id: client_id.into(),
                    client_secret: client_secret.into(),
                    redirect_uri,
                    max_age_seconds,
                })
            }
        };

        NewTenant { slug, auth }
    }
}

/// Authentication configuration for a static tenant entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum StaticTenantAuthConfig {
    Disabled,
    Passkey,
    Oidc {
        issuer_url: HttpUrl,
        client_id: NonEmptyText,
        client_secret: NonEmptyText,
        #[serde(default)]
        redirect_uri: Option<HttpUrl>,
        #[serde(default)]
        max_age_seconds: Option<u64>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_url_validates_scheme_and_host() {
        let valid: HttpUrl = "https://idp.example/realms/dev".parse().unwrap();

        assert_eq!(valid.as_str(), "https://idp.example/realms/dev");
        assert!(
            "http://localhost:8080/realms/dev"
                .parse::<HttpUrl>()
                .is_ok()
        );

        for bad in ["", "ftp://idp.example", "not-a-url", "https://"] {
            assert_eq!(bad.parse::<HttpUrl>(), Err(InvalidHttpUrl), "{bad}");
        }
    }

    #[test]
    fn non_empty_text_rejects_blank_values() {
        let valid: NonEmptyText = "canopy-web".parse().unwrap();

        assert_eq!(valid.as_str(), "canopy-web");

        for bad in ["", "   ", "\t\n"] {
            assert_eq!(bad.parse::<NonEmptyText>(), Err(EmptyTextError), "{bad}");
        }
    }

    #[test]
    fn converts_static_tenant_config_into_new_tenant() {
        let origin = PublicOrigin::new_unchecked("https://canopy.example");

        let config = StaticTenantConfig {
            slug: "acme".parse().unwrap(),
            auth: StaticTenantAuthConfig::Oidc {
                issuer_url: "https://idp.example".parse().unwrap(),
                client_id: "canopy-web".parse().unwrap(),
                client_secret: "secret".parse().unwrap(),
                redirect_uri: Some(
                    "https://canopy.example/t/acme/api/auth/callback"
                        .parse()
                        .unwrap(),
                ),
                max_age_seconds: Some(300),
            },
            root_plugin: None,
            root_plugin_config: None,
        };

        let new_tenant = config.into_new_tenant(&origin);

        assert_eq!(new_tenant.slug.as_ref(), "acme");

        match new_tenant.auth {
            AuthConfig::Oidc(oidc) => {
                assert_eq!(oidc.issuer_url, "https://idp.example");
                assert_eq!(oidc.client_id, "canopy-web");
                assert_eq!(oidc.client_secret, "secret");
                assert_eq!(
                    oidc.redirect_uri,
                    "https://canopy.example/t/acme/api/auth/callback"
                );
                assert_eq!(oidc.max_age_seconds, Some(300));
            }
            AuthConfig::Disabled | AuthConfig::Passkey => panic!("expected OIDC auth config"),
        }

        let defaulted = StaticTenantConfig {
            slug: "beta".parse().unwrap(),
            auth: StaticTenantAuthConfig::Oidc {
                issuer_url: "https://idp.example".parse().unwrap(),
                client_id: "canopy-web".parse().unwrap(),
                client_secret: "secret".parse().unwrap(),
                redirect_uri: None,
                max_age_seconds: None,
            },
            root_plugin: None,
            root_plugin_config: None,
        }
        .into_new_tenant(&origin);

        match defaulted.auth {
            AuthConfig::Oidc(oidc) => {
                assert_eq!(
                    oidc.redirect_uri,
                    "https://canopy.example/t/beta/api/auth/callback"
                );
            }
            AuthConfig::Disabled | AuthConfig::Passkey => panic!("expected OIDC auth config"),
        }
    }
}
