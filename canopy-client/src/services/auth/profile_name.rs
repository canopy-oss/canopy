use std::{fmt, str::FromStr};

/// Validated profile identifier safe for file paths and keyrings.
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(try_from = "String")]
pub struct ProfileName(String);

/// Error returned when parsing a [`ProfileName`].
#[derive(Debug, thiserror::Error)]
#[error(
    "profile names must start with a letter or digit and contain only ASCII letters, digits, hyphens and underscores (up to 64 characters)"
)]
pub struct InvalidProfileName;

impl Default for ProfileName {
    fn default() -> Self {
        Self("default".into())
    }
}

impl ProfileName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProfileName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for ProfileName {
    type Error = InvalidProfileName;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl FromStr for ProfileName {
    type Err = InvalidProfileName;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.len() > 64
            || !value
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            || !value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            return Err(InvalidProfileName);
        }

        Ok(Self(value.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_names_without_path_or_keyring_separators() {
        assert_eq!(
            "work-2_us".parse::<ProfileName>().unwrap().to_string(),
            "work-2_us",
        );

        for name in ["", "-a", "a b", "a:b", "../work", "a@b", &"a".repeat(65)] {
            assert!(name.parse::<ProfileName>().is_err());
        }
    }
}
