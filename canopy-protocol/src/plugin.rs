//! Shared plugin identity, content digest, and policy types.

use std::{cmp::Ordering, fmt, str::FromStr};

use serde::{Deserialize, Serialize};

const MAX_NPM_PACKAGE_NAME_LEN: usize = 214;
const MAX_VERSION_LEN: usize = 128;
const SHA256_HEX_LEN: usize = 64;

/// Validated npm package name (`name` or `@scope/name`), lowercase URL-safe ASCII up to 214 bytes.
#[derive(Debug, Clone, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PluginName(String);

impl PluginName {
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidName> {
        let value = value.into();

        if value.is_empty() || value.len() > MAX_NPM_PACKAGE_NAME_LEN {
            return Err(InvalidName);
        }

        if let Some(rest) = value.strip_prefix('@') {
            let (scope, package) = rest.split_once('/').ok_or(InvalidName)?;

            if !valid_npm_segment(scope) || !valid_npm_segment(package) {
                return Err(InvalidName);
            }
        } else if !valid_npm_segment(&value) {
            return Err(InvalidName);
        }

        Ok(Self(value))
    }

    pub fn new_unchecked(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns the `@scope` segment (without leading `@`) for scoped packages.
    pub fn scope(&self) -> Option<&str> {
        self.0
            .strip_prefix('@')
            .and_then(|rest| rest.split_once('/'))
            .map(|(scope, _)| scope)
    }

    /// Returns the unscoped package name segment.
    pub fn package_name(&self) -> &str {
        self.0
            .strip_prefix('@')
            .and_then(|rest| rest.split_once('/'))
            .map_or(self.0.as_str(), |(_, package)| package)
    }
}

impl FromStr for PluginName {
    type Err = InvalidName;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

impl TryFrom<String> for PluginName {
    type Error = InvalidName;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<PluginName> for String {
    fn from(value: PluginName) -> Self {
        value.0
    }
}

impl fmt::Display for PluginName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "invalid plugin name: expected a valid lowercase npm package name (`name` or `@scope/name`) of at most 214 bytes"
)]
pub struct InvalidName;

impl<E> From<InvalidName> for crate::rpc::RpcError<E> {
    fn from(error: InvalidName) -> Self {
        Self::Other(anyhow::anyhow!(error))
    }
}

fn valid_npm_segment(value: &str) -> bool {
    let bytes = value.as_bytes();

    if bytes.is_empty() {
        return false;
    }

    if !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return false;
    }

    bytes.iter().all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'.' | b'_')
    })
}

/// Validated SemVer version matching npm package versions (no build metadata).
#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PluginVersion(String);

impl PluginVersion {
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidVersion> {
        let value = value.into();

        if value.is_empty() || value.len() > MAX_VERSION_LEN || value.contains('+') {
            return Err(InvalidVersion);
        }

        let parsed = semver::Version::parse(&value).map_err(|_| InvalidVersion)?;

        if !parsed.build.is_empty() {
            return Err(InvalidVersion);
        }

        Ok(Self(value))
    }

    pub fn new_unchecked(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Parses this version into a [`semver::Version`] for precedence comparisons.
    pub fn semver(&self) -> semver::Version {
        semver::Version::parse(&self.0).expect("validated SemVer PluginVersion")
    }
}

impl Ord for PluginVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.semver()
            .cmp(&other.semver())
            .then_with(|| self.0.cmp(&other.0))
    }
}

impl PartialOrd for PluginVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl FromStr for PluginVersion {
    type Err = InvalidVersion;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

impl TryFrom<String> for PluginVersion {
    type Error = InvalidVersion;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<PluginVersion> for String {
    fn from(value: PluginVersion) -> Self {
        value.0
    }
}

impl fmt::Display for PluginVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid plugin version: expected a SemVer version such as `1.0.0` or `1.0.0-rc.1`")]
pub struct InvalidVersion;

impl<E> From<InvalidVersion> for crate::rpc::RpcError<E> {
    fn from(error: InvalidVersion) -> Self {
        Self::Other(anyhow::anyhow!(error))
    }
}

/// Validated lowercase hexadecimal SHA-256 content digest for a plugin archive.
#[derive(Debug, Clone, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PluginDigest(String);

impl PluginDigest {
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidDigest> {
        let value = value.into();

        if value.len() != SHA256_HEX_LEN
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        {
            return Err(InvalidDigest);
        }

        Ok(Self(value))
    }

    pub fn new_unchecked(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for PluginDigest {
    type Err = InvalidDigest;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

impl TryFrom<String> for PluginDigest {
    type Error = InvalidDigest;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<PluginDigest> for String {
    fn from(value: PluginDigest) -> Self {
        value.0
    }
}

impl fmt::Display for PluginDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid plugin digest: expected a 64-character lowercase hexadecimal SHA-256 digest")]
pub struct InvalidDigest;

/// JSON object map used for plugin configuration and metadata.
pub type JsonObject = serde_json::Map<String, serde_json::Value>;

/// Access policy for a plugin instance or event.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum PluginPolicy {
    #[default]
    Inherited,
    Public,
    Membership {
        #[serde(default)]
        users: Vec<crate::UserId>,
        #[serde(default)]
        groups: Vec<crate::GroupId>,
    },
}

#[cfg(test)]
mod tests {
    use super::{
        InvalidDigest, InvalidName, InvalidVersion, PluginDigest, PluginName, PluginVersion,
    };

    #[test]
    fn accepts_valid_npm_names() {
        for (value, scope, package) in [
            ("my-plugin", None, "my-plugin"),
            ("todo", None, "todo"),
            ("a.b_c-1", None, "a.b_c-1"),
            (
                "@canopy/plugin-workspace",
                Some("canopy"),
                "plugin-workspace",
            ),
            ("@acme/notes", Some("acme"), "notes"),
            ("@a1/b_2.c-3", Some("a1"), "b_2.c-3"),
        ] {
            let name = PluginName::new(value).unwrap();

            assert_eq!(name.as_str(), value);
            assert_eq!(name.to_string(), value);
            assert_eq!(name.scope(), scope);
            assert_eq!(name.package_name(), package);
        }
    }

    #[test]
    fn rejects_invalid_npm_names() {
        for value in [
            "",
            "/",
            "/myplugin",
            "canopy/todo",
            "@",
            "@canopy",
            "@canopy/",
            "@/todo",
            "@canopy/todo/v2",
            "@Canopy/todo",
            "MyPlugin",
            ".hidden",
            "_private",
            "@.scope/todo",
            "@_scope/todo",
            "@scope/.todo",
            "@scope/_todo",
            "my~plugin",
            "my!plugin",
            "my plugin",
            " myplugin",
            "myplugin ",
            "myplugin\n",
            "my\0plugin",
            "my\\plugin",
            "../escape",
            "@scope/todo@1.0.0",
            "@scope/todo:1.0.0",
            "tömleavy",
            "插件",
        ] {
            assert_eq!(PluginName::new(value), Err(InvalidName), "{value:?}");
            assert_eq!(value.parse::<PluginName>(), Err(InvalidName), "{value:?}");

            assert_eq!(
                PluginName::try_from(value.to_owned()),
                Err(InvalidName),
                "{value:?}"
            );
        }
    }

    #[test]
    fn enforces_npm_name_length_limit() {
        let maximum = format!("@a/{}", "b".repeat(211));
        let too_long = format!("{maximum}b");

        assert_eq!(PluginName::new(&maximum).unwrap().as_str(), maximum);
        assert_eq!(PluginName::new(too_long), Err(InvalidName));
    }

    #[test]
    fn accepts_valid_semver_versions_and_orders_by_semver() {
        for value in ["0.0.1", "0.1.0", "1.0.0", "1.0.0-alpha.1", "2.10.3-rc.2"] {
            let version = PluginVersion::new(value).unwrap();

            assert_eq!(version.as_str(), value);
            assert_eq!(version.to_string(), value);
            assert_eq!(value.parse::<PluginVersion>().unwrap(), version);
            assert_eq!(PluginVersion::try_from(value.to_owned()).unwrap(), version);
        }

        let v1_pre = PluginVersion::new("1.0.0-rc.1").unwrap();
        let v1 = PluginVersion::new("1.0.0").unwrap();
        let v1_10 = PluginVersion::new("1.10.0").unwrap();
        let v1_2 = PluginVersion::new("1.2.0").unwrap();

        assert!(v1_pre < v1);
        assert!(v1 < v1_2);
        assert!(v1_2 < v1_10);
    }

    #[test]
    fn rejects_invalid_versions() {
        for value in [
            "",
            "1",
            "1.0",
            "v1.0.0",
            "latest",
            "01.0.0",
            "1.0.0+build.1",
            ".1.0.0",
            "-1.0.0",
            " 1.0.0",
            "1.0.0 ",
            "1.0.0/extra",
            "1.0.0:tag",
        ] {
            assert_eq!(PluginVersion::new(value), Err(InvalidVersion), "{value:?}");

            assert_eq!(
                value.parse::<PluginVersion>(),
                Err(InvalidVersion),
                "{value:?}"
            );
        }
    }

    #[test]
    fn validates_sha256_digests() {
        let valid = "a".repeat(64);
        let digest = PluginDigest::new(&valid).unwrap();

        assert_eq!(digest.as_str(), valid);
        assert_eq!(digest.to_string(), valid);

        for invalid in [
            "",
            &"a".repeat(63),
            &"a".repeat(65),
            &"A".repeat(64),
            &"g".repeat(64),
        ] {
            assert_eq!(PluginDigest::new(invalid), Err(InvalidDigest), "{invalid}");
        }
    }
}
