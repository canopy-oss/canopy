use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;

/// A nonempty, relative UTF-8 plugin file path using `/` separators.
///
/// Rejects empty, `.` and `..` components, backslashes, colons, and NUL bytes.
/// Input is preserved without normalization. This validates the path syntax;
/// archive entry types and duplicate paths are checked separately.
#[derive(Debug, Clone, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub struct PluginFilePath(PathBuf);

impl PluginFilePath {
    pub fn new(value: impl Into<PathBuf>) -> Result<Self, InvalidFilePath> {
        let path = value.into();
        let value = path.to_str().ok_or(InvalidFilePath)?;

        if value.is_empty()
            || value.contains(['\\', ':', '\0'])
            || value
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
            || path
                .components()
                .any(|part| !matches!(part, Component::Normal(_)))
        {
            return Err(InvalidFilePath);
        }

        Ok(Self(path))
    }

    pub fn new_unchecked(value: impl Into<PathBuf>) -> Self {
        Self(value.into())
    }

    pub fn as_path(&self) -> &Path {
        &self.0
    }

    pub fn server_module() -> Self {
        Self::new_unchecked("server.js")
    }

    pub fn frontend_script() -> Self {
        Self::new_unchecked("frontend.js")
    }
}

impl FromStr for PluginFilePath {
    type Err = InvalidFilePath;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

impl TryFrom<PathBuf> for PluginFilePath {
    type Error = InvalidFilePath;

    fn try_from(value: PathBuf) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl TryFrom<String> for PluginFilePath {
    type Error = InvalidFilePath;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl AsRef<Path> for PluginFilePath {
    fn as_ref(&self) -> &Path {
        self.as_path()
    }
}

impl fmt::Display for PluginFilePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.display().fmt(f)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "invalid plugin file path: expected a nonempty relative UTF-8 path without empty, dot, or parent components, backslashes, colons, or NUL bytes"
)]
pub struct InvalidFilePath;

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{InvalidFilePath, PluginFilePath};

    #[test]
    fn accepts_valid_paths_without_changing_them() {
        for value in [
            "plugin.wasm",
            "assets/message.txt",
            "nested/deep/plugin.wasm",
            ".config",
            "assets/my file.txt",
            "assets/插件.txt",
            "file..txt",
            "UPPER_case-1.txt",
        ] {
            let path = PluginFilePath::new(value).unwrap();

            assert_eq!(path.as_path(), Path::new(value));
            assert_eq!(path.as_ref(), Path::new(value));
            assert_eq!(path.to_string(), value);
            assert_eq!(value.parse::<PluginFilePath>().unwrap(), path);
            assert_eq!(PluginFilePath::try_from(value.to_owned()).unwrap(), path);
            assert_eq!(
                PluginFilePath::try_from(PathBuf::from(value)).unwrap(),
                path
            );
        }
    }

    #[test]
    fn rejects_invalid_paths_through_every_constructor() {
        for value in [
            "",
            "/",
            "/absolute",
            "//server/share/file",
            "assets/",
            "assets//file",
            ".",
            "..",
            "./plugin.wasm",
            "../plugin.wasm",
            "assets/./plugin.wasm",
            "assets/../plugin.wasm",
            "assets/.",
            "assets/..",
            "C:/plugin.wasm",
            "C:plugin.wasm",
            "C:\\plugin.wasm",
            "assets\\plugin.wasm",
            "\\\\server\\share\\file",
            "plugin.wasm:stream",
            "plugin\0.wasm",
        ] {
            assert_eq!(
                PluginFilePath::new(value),
                Err(InvalidFilePath),
                "{value:?}"
            );

            assert_eq!(
                value.parse::<PluginFilePath>(),
                Err(InvalidFilePath),
                "{value:?}"
            );

            assert_eq!(
                PluginFilePath::try_from(value.to_owned()),
                Err(InvalidFilePath),
                "{value:?}"
            );

            assert_eq!(
                PluginFilePath::try_from(PathBuf::from(value)),
                Err(InvalidFilePath),
                "{value:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn rejects_non_utf8_paths() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        let path = PathBuf::from(OsString::from_vec(vec![b'a', 0xff]));

        assert_eq!(PluginFilePath::new(path.clone()), Err(InvalidFilePath));
        assert_eq!(PluginFilePath::try_from(path), Err(InvalidFilePath));
    }
}
