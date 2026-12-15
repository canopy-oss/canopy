use std::{fmt, path::Path, str::FromStr};

/// Validation error returned when parsing a [`BinaryName`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("unsupported binary name")]
pub struct InvalidBinaryName;

/// Validated Cargo binary target name consisting of a single path segment.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BinaryName(String);

impl BinaryName {
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidBinaryName> {
        let value = value.into();

        if Path::new(&value).components().count() != 1 || value.contains(['/', '\\']) {
            return Err(InvalidBinaryName);
        }

        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for BinaryName {
    type Err = InvalidBinaryName;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

impl TryFrom<String> for BinaryName {
    type Error = InvalidBinaryName;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl AsRef<str> for BinaryName {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<Path> for BinaryName {
    fn as_ref(&self) -> &Path {
        Path::new(self.as_str())
    }
}

impl fmt::Display for BinaryName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_single_segment_names() {
        let name: BinaryName = "hello_world".parse().unwrap();

        assert_eq!(name.as_str(), "hello_world");
    }

    #[test]
    fn rejects_empty_and_path_separator_names() {
        assert_eq!(BinaryName::new(""), Err(InvalidBinaryName));
        assert_eq!(BinaryName::new("a/b"), Err(InvalidBinaryName));
        assert_eq!(BinaryName::new(r"a\b"), Err(InvalidBinaryName));
        assert_eq!(BinaryName::new("../bin"), Err(InvalidBinaryName));
    }
}
