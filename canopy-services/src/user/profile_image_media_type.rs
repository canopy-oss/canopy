use std::{fmt, str::FromStr};

/// Error returned when a profile image media type is not a permitted raster format.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unsupported profile image media type")]
pub struct InvalidProfileImageMediaType;

/// Validated raster media type permitted for stored and served user profile images.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProfileImageMediaType {
    Png,
    Jpeg,
    Webp,
    Gif,
    Avif,
}

impl ProfileImageMediaType {
    /// Returns the canonical lowercase MIME type string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Gif => "image/gif",
            Self::Avif => "image/avif",
        }
    }
}

impl FromStr for ProfileImageMediaType {
    type Err = InvalidProfileImageMediaType;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let essence = value
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();

        match essence.as_str() {
            "image/png" => Ok(Self::Png),
            "image/jpeg" => Ok(Self::Jpeg),
            "image/webp" => Ok(Self::Webp),
            "image/gif" => Ok(Self::Gif),
            "image/avif" => Ok(Self::Avif),
            _ => Err(InvalidProfileImageMediaType),
        }
    }
}

impl TryFrom<&str> for ProfileImageMediaType {
    type Error = InvalidProfileImageMediaType;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl AsRef<str> for ProfileImageMediaType {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for ProfileImageMediaType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<ProfileImageMediaType> for String {
    fn from(value: ProfileImageMediaType) -> Self {
        value.as_str().to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_supported_raster_media_types_with_optional_parameters() {
        for (input, expected) in [
            ("image/png", ProfileImageMediaType::Png),
            ("IMAGE/JPEG; charset=binary", ProfileImageMediaType::Jpeg),
            ("  image/webp  ", ProfileImageMediaType::Webp),
            ("image/gif", ProfileImageMediaType::Gif),
            ("image/avif", ProfileImageMediaType::Avif),
        ] {
            let parsed = ProfileImageMediaType::try_from(input).unwrap();

            assert_eq!(parsed, expected);
        }
    }

    #[test]
    fn rejects_svg_non_images_and_malformed_media_types() {
        for input in [
            "",
            "image/",
            "image/svg+xml",
            "image/svg+xml; charset=utf-8",
            "image/png,injected",
            "image/png\r\nX-Injected: 1",
            "text/html",
            "application/octet-stream",
            "image/x-icon",
        ] {
            assert!(
                ProfileImageMediaType::try_from(input).is_err(),
                "expected {input:?} to be rejected"
            );
        }
    }
}
