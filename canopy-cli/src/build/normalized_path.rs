use std::{
    fmt,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};

/// Errors returned when resolving a [`NormalizedPath`].
#[derive(Debug, thiserror::Error)]
pub enum NormalizedPathError {
    #[error("path has no existing ancestor")]
    NoExistingAncestor,
    #[error("path has no parent")]
    NoParent,
    #[error("failed to resolve path: {0}")]
    Resolve(#[source] anyhow::Error),
}

/// Absolute, lexically cleaned path canonicalized from its deepest existing ancestor.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NormalizedPath(PathBuf);

impl NormalizedPath {
    pub fn as_path(&self) -> &Path {
        &self.0
    }

    pub fn into_path_buf(self) -> PathBuf {
        self.0
    }

    pub fn starts_with(&self, base: &Self) -> bool {
        self.0.starts_with(&base.0)
    }
}

impl AsRef<Path> for NormalizedPath {
    fn as_ref(&self) -> &Path {
        self.as_path()
    }
}

impl fmt::Display for NormalizedPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.display())
    }
}

impl TryFrom<&Path> for NormalizedPath {
    type Error = NormalizedPathError;

    fn try_from(path: &Path) -> Result<Self, Self::Error> {
        let absolute = std::path::absolute(path)
            .map_err(|error| NormalizedPathError::Resolve(error.into()))?;

        let mut cleaned = PathBuf::new();

        for component in absolute.components() {
            match component {
                Component::CurDir => {}
                Component::ParentDir => {
                    cleaned.pop();
                }
                _ => cleaned.push(component),
            }
        }

        let mut ancestor = cleaned.as_path();
        let mut suffix = Vec::new();

        loop {
            match ancestor.canonicalize() {
                Ok(mut resolved) => {
                    for part in suffix.into_iter().rev() {
                        resolved.push(part);
                    }

                    return Ok(Self(resolved));
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    let file_name = ancestor
                        .file_name()
                        .ok_or(NormalizedPathError::NoExistingAncestor)?;

                    suffix.push(file_name);

                    ancestor = ancestor.parent().ok_or(NormalizedPathError::NoParent)?;
                }
                Err(error) => {
                    return Err(NormalizedPathError::Resolve(anyhow::anyhow!(
                        "resolve {}: {error}",
                        path.display()
                    )));
                }
            }
        }
    }
}

impl TryFrom<PathBuf> for NormalizedPath {
    type Error = NormalizedPathError;

    fn try_from(path: PathBuf) -> Result<Self, Self::Error> {
        Self::try_from(path.as_path())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_dot_and_parent_components_for_nonexistent_leaf() {
        let temp = tempfile::tempdir().unwrap();
        let raw = temp.path().join("a/./b/../c/missing.plugin");

        let normalized = NormalizedPath::try_from(raw.as_path()).unwrap();
        let expected = temp
            .path()
            .canonicalize()
            .unwrap()
            .join("a/c/missing.plugin");

        assert_eq!(normalized.as_path(), expected.as_path());
    }

    #[cfg(unix)]
    #[test]
    fn resolves_symlinks_on_existing_ancestor_for_nonexistent_suffix() {
        let temp = tempfile::tempdir().unwrap();
        let real_dir = temp.path().join("real");
        let link_dir = temp.path().join("link");

        std::fs::create_dir_all(&real_dir).unwrap();
        std::os::unix::fs::symlink(&real_dir, &link_dir).unwrap();

        let normalized = NormalizedPath::try_from(link_dir.join("nested/out.wasm")).unwrap();
        let expected = real_dir.canonicalize().unwrap().join("nested/out.wasm");

        assert_eq!(normalized.as_path(), expected.as_path());
    }

    #[test]
    fn checks_prefix_relationship() {
        let temp = tempfile::tempdir().unwrap();

        let parent = NormalizedPath::try_from(temp.path().join("public")).unwrap();
        let child = NormalizedPath::try_from(temp.path().join("public/out.plugin")).unwrap();
        let sibling = NormalizedPath::try_from(temp.path().join("other.plugin")).unwrap();

        assert!(child.starts_with(&parent));
        assert!(!sibling.starts_with(&parent));
    }
}
