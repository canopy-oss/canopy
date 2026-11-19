use std::{fmt, str::FromStr};

/// An OCI-compatible tag of 1–128 ASCII bytes, not necessarily a SemVer version.
/// Starts with a letter, digit, or underscore; subsequent characters may also
/// include dots and hyphens. Input is preserved without normalization.
///
/// Matches `[a-zA-Z0-9_][a-zA-Z0-9._-]{0,127}` from the
/// [OCI Distribution Specification](https://github.com/opencontainers/distribution-spec/blob/main/spec.md#pulling-manifests).
#[derive(Debug, Clone, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

#[cfg(test)]
mod tests {
    use super::{InvalidVersion, PluginVersion};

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
    fn enforces_length_limit_through_every_constructor() {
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
