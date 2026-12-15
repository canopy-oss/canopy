use std::{fmt, str::FromStr};

use canopy_plugin_registry::{
    InvalidName, InvalidVersion, PluginIdentity, PluginName, PluginVersion,
};
use oci_client::Reference;

/// Validation errors returned when parsing a [`PublishReference`].
#[derive(Debug, thiserror::Error)]
pub enum InvalidPublishReference {
    #[error("use a fully qualified OCI reference")]
    UnqualifiedRegistry,
    #[error("invalid OCI reference: {0}")]
    InvalidFormat(#[source] anyhow::Error),
    #[error("publishing requires a version tag, not a digest")]
    DigestNotAllowed,
    #[error("publishing requires a version tag")]
    MissingTag,
    #[error(transparent)]
    InvalidName(#[from] InvalidName),
    #[error(transparent)]
    InvalidVersion(#[from] InvalidVersion),
}

/// Validated, fully qualified OCI plugin reference with a version tag and [`PluginIdentity`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishReference {
    raw: String,
    registry: String,
    identity: PluginIdentity,
}

impl PublishReference {
    pub fn parse(value: &str) -> Result<Self, InvalidPublishReference> {
        let (host, rest) = value
            .split_once('/')
            .ok_or(InvalidPublishReference::UnqualifiedRegistry)?;

        if host.is_empty() || !(host.contains('.') || host.contains(':') || host == "localhost") {
            return Err(InvalidPublishReference::UnqualifiedRegistry);
        }

        let reference: Reference = value.parse().map_err(|error: oci_client::ParseError| {
            InvalidPublishReference::InvalidFormat(error.into())
        })?;

        if reference.digest().is_some() {
            return Err(InvalidPublishReference::DigestNotAllowed);
        }

        if !rest.contains(':') {
            return Err(InvalidPublishReference::MissingTag);
        }

        let tag = reference.tag().ok_or(InvalidPublishReference::MissingTag)?;

        let name: PluginName = reference.repository().parse()?;
        let version: PluginVersion = tag.parse()?;

        Ok(Self {
            raw: value.to_owned(),
            registry: reference.registry().to_owned(),
            identity: PluginIdentity::new(name, version),
        })
    }

    pub fn as_str(&self) -> &str {
        &self.raw
    }

    pub fn registry(&self) -> &str {
        &self.registry
    }

    pub fn identity(&self) -> &PluginIdentity {
        &self.identity
    }
}

impl FromStr for PublishReference {
    type Err = InvalidPublishReference;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl TryFrom<String> for PublishReference {
    type Error = InvalidPublishReference;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl fmt::Display for PublishReference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_qualified_oci_reference_with_tag() {
        let reference: PublishReference = "localhost:5000/test/demo:1.0.0".parse().unwrap();

        assert_eq!(reference.registry(), "localhost:5000");
        assert_eq!(reference.identity().name.as_str(), "test/demo");
        assert_eq!(reference.identity().version.as_str(), "1.0.0");
        assert_eq!(reference.to_string(), "localhost:5000/test/demo:1.0.0");
    }

    #[test]
    fn rejects_unqualified_registry() {
        let error = PublishReference::parse("test/demo:1.0.0").unwrap_err();

        assert!(matches!(
            error,
            InvalidPublishReference::UnqualifiedRegistry
        ));
    }

    #[test]
    fn rejects_digest_references() {
        let error = PublishReference::parse(
            "ghcr.io/test/demo@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        )
        .unwrap_err();

        assert!(matches!(error, InvalidPublishReference::DigestNotAllowed));
    }

    #[test]
    fn rejects_missing_tag_and_invalid_plugin_name() {
        let missing_tag = PublishReference::parse("ghcr.io/test/demo").unwrap_err();

        assert!(matches!(missing_tag, InvalidPublishReference::MissingTag));

        let invalid_name = PublishReference::parse("ghcr.io/onlyone:1.0.0").unwrap_err();

        assert!(matches!(
            invalid_name,
            InvalidPublishReference::InvalidName(_)
        ));
    }
}
