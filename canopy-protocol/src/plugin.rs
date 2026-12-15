//! Shared plugin identity and instance creation types.

use std::{fmt, str::FromStr};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::PluginInstanceId;

/// A `namespace/plugin` name of at most 255 bytes. Both components contain
/// lowercase ASCII letters and digits, with single underscores between them.
#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct PluginName(String);

impl PluginName {
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidName> {
        let value = value.into();

        if value.len() > 255 {
            return Err(InvalidName);
        }

        let (namespace, plugin) = value.split_once('/').ok_or(InvalidName)?;

        if !valid_component(namespace) || !valid_component(plugin) {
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

impl fmt::Display for PluginName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "invalid plugin name: expected namespace/plugin with lowercase ASCII letters, digits, and single internal underscores, at most 255 bytes"
)]
pub struct InvalidName;

impl<E> From<InvalidName> for crate::rpc::RpcError<E> {
    fn from(error: InvalidName) -> Self {
        Self::Other(anyhow::anyhow!(error))
    }
}

fn valid_component(value: &str) -> bool {
    value.split('_').all(|part| {
        !part.is_empty()
            && part
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    })
}

/// An OCI-compatible tag of 1–128 ASCII bytes, not necessarily a SemVer version.
/// Starts with a letter, digit, or underscore; subsequent characters may also
/// include dots and hyphens. Input is preserved without normalization.
#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct PluginVersion(String);

impl PluginVersion {
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidVersion> {
        let value = value.into();

        if value.is_empty()
            || value.len() > 128
            || !value.bytes().enumerate().all(|(index, byte)| {
                byte.is_ascii_alphanumeric()
                    || byte == b'_'
                    || (index > 0 && matches!(byte, b'.' | b'-'))
            })
        {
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

impl fmt::Display for PluginVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "invalid plugin version: expected 1–128 ASCII characters, starting with a letter, digit, or underscore, followed by letters, digits, underscores, dots, or hyphens"
)]
pub struct InvalidVersion;

impl<E> From<InvalidVersion> for crate::rpc::RpcError<E> {
    fn from(error: InvalidVersion) -> Self {
        Self::Other(anyhow::anyhow!(error))
    }
}

/// Validated plugin name and version pair.
#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginIdentity {
    pub name: PluginName,
    pub version: PluginVersion,
}

impl PluginIdentity {
    pub fn new(name: PluginName, version: PluginVersion) -> Self {
        Self { name, version }
    }
}

/// Exclusive position in a directory ordered by creation time and instance ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildCursor {
    pub created_at: DateTime<Utc>,
    pub id: PluginInstanceId,
}

impl From<&PluginInstance> for ChildCursor {
    fn from(instance: &PluginInstance) -> Self {
        Self {
            created_at: instance.created_at,
            id: instance.id,
        }
    }
}

/// A page of direct children, optionally restricted to one plugin identity.
#[derive(Debug, Clone)]
pub struct ChildQuery {
    pub plugin: Option<PluginIdentity>,
    pub after: Option<ChildCursor>,
    pub limit: std::num::NonZeroU16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildPage {
    pub children: Vec<PluginInstance>,
    pub next: Option<ChildCursor>,
}

/// JSON object map used for plugin instance configuration and metadata.
pub type JsonObject = serde_json::Map<String, serde_json::Value>;

/// Installed plugin instance record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginInstance {
    pub id: PluginInstanceId,
    pub identity: PluginIdentity,
    pub parent: Option<PluginInstanceId>,
    pub config: JsonObject,
    pub metadata: JsonObject,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub created_by: crate::UserId,
    pub updated_by: crate::UserId,
}

/// Public summary of a plugin instance without server-only configuration or metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginDescription {
    pub instance_id: PluginInstanceId,
    pub name: PluginName,
    pub version: PluginVersion,
}

impl From<PluginInstance> for PluginDescription {
    fn from(value: PluginInstance) -> Self {
        Self {
            instance_id: value.id,
            name: value.identity.name,
            version: value.identity.version,
        }
    }
}

/// Parameters for creating a new plugin instance.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewPluginInstance {
    pub plugin: PluginIdentity,
    pub parent: Option<PluginInstanceId>,
    #[serde(default)]
    pub config: JsonObject,
    #[serde(default)]
    pub metadata: JsonObject,
}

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
    use super::{InvalidName, InvalidVersion, PluginName, PluginVersion};

    #[test]
    fn accepts_valid_names_without_changing_them() {
        for value in [
            "tomleavy/myplugin",
            "tom_leavy/my_plugin2",
            "a/b",
            "1/2",
            "a_1_b/2_c_3",
        ] {
            let name = PluginName::new(value).unwrap();

            assert_eq!(name.as_str(), value);
            assert_eq!(name.to_string(), value);
        }
    }

    #[test]
    fn rejects_invalid_names_through_every_constructor() {
        for value in [
            "",
            "myplugin",
            "/",
            "/myplugin",
            "tomleavy/",
            "tomleavy//myplugin",
            "tomleavy/myplugin/v2",
            "TomLeavy/myplugin",
            "tomleavy/MyPlugin",
            "_tomleavy/myplugin",
            "tomleavy_/myplugin",
            "tomleavy/_myplugin",
            "tomleavy/myplugin_",
            "tom__leavy/myplugin",
            "tomleavy/my__plugin",
            "tom-leavy/myplugin",
            "tomleavy/my.plugin",
            "tomleavy/myplugin:1.0",
            "tomleavy/myplugin@sha256:abc",
            " tomleavy/myplugin",
            "tomleavy/myplugin ",
            "tomleavy/my plugin",
            "tomleavy/myplugin\n",
            "tomleavy/my\0plugin",
            "tomleavy\\myplugin",
            "tomleavy/../myplugin",
            "tömleavy/myplugin",
            "tomleavy/插件",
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
    fn enforces_name_length_limit() {
        let maximum = format!("a/{}", "b".repeat(253));
        let too_long = format!("{maximum}b");

        assert_eq!(PluginName::new(&maximum).unwrap().as_str(), maximum);
        assert_eq!(PluginName::new(too_long), Err(InvalidName));
    }

    #[test]
    fn accepts_valid_versions_without_changing_them() {
        for value in [
            "1.0.0",
            "1.0.0-rc.1",
            "v2",
            "latest",
            "RC_1",
            "0",
            "a",
            "_",
            "_preview",
            "v1.-_",
        ] {
            let version = PluginVersion::new(value).unwrap();

            assert_eq!(version.as_str(), value);
            assert_eq!(version.to_string(), value);
            assert_eq!(value.parse::<PluginVersion>().unwrap(), version);
            assert_eq!(PluginVersion::try_from(value.to_owned()).unwrap(), version);
        }
    }

    #[test]
    fn rejects_invalid_versions_through_every_constructor() {
        for value in [
            "",
            ".1",
            "-1",
            " 1.0.0",
            "1.0.0 ",
            "1 0",
            "1\n",
            "1\r",
            "1\t",
            "1\0",
            "1/2",
            "1\\2",
            "1:2",
            "1@sha256:abc",
            "1.0.0+build",
            "vérsion",
            "版本",
        ] {
            assert_eq!(PluginVersion::new(value), Err(InvalidVersion), "{value:?}");

            assert_eq!(
                value.parse::<PluginVersion>(),
                Err(InvalidVersion),
                "{value:?}"
            );

            assert_eq!(
                PluginVersion::try_from(value.to_owned()),
                Err(InvalidVersion),
                "{value:?}"
            );
        }
    }

    #[test]
    fn enforces_version_length_limit() {
        let maximum = "a".repeat(128);
        let too_long = "a".repeat(129);
        let expected = PluginVersion::new(&maximum).unwrap();

        assert_eq!(expected.as_str(), maximum);
        assert_eq!(maximum.parse::<PluginVersion>().unwrap(), expected);
        assert_eq!(PluginVersion::try_from(maximum).unwrap(), expected);
        assert_eq!(PluginVersion::new(&too_long), Err(InvalidVersion));
        assert_eq!(too_long.parse::<PluginVersion>(), Err(InvalidVersion));
        assert_eq!(PluginVersion::try_from(too_long), Err(InvalidVersion));
    }
}
