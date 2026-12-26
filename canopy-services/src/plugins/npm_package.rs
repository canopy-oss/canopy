//! Validated npm plugin tarball metadata and security inspector.

use std::{
    collections::HashSet,
    io::{self, Read},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use canopy_protocol::{PluginDigest, PluginFilePath, PluginName, PluginVersion};
use flate2::read::GzDecoder;
use serde::Deserialize;

use super::archive::{
    BoundedReader, DIST_FILES_PREFIX, MAX_ARCHIVE_ENTRIES, MAX_BUNDLE_FILES,
    MAX_UNCOMPRESSED_BUNDLE_BYTES, PluginArchiveError,
};

const MAX_DISPLAY_NAME_LEN: usize = 100;
const MAX_DESCRIPTION_LEN: usize = 500;
const MAX_PACKAGE_JSON_BYTES: usize = 256 * 1024;
const PACKAGE_JSON_PATH: &str = "package/package.json";

#[derive(Debug, Deserialize)]
struct PackageJson {
    name: String,
    version: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    canopy: Option<CanopyPackageMetadata>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CanopyPackageMetadata {
    #[serde(default)]
    display_name: Option<String>,
}

/// Errors returned when validating an uploaded npm plugin `.tgz` archive.
#[derive(Debug, thiserror::Error)]
pub enum NpmPluginPackageError {
    #[error("plugin archive exceeds maximum size of {max_bytes} bytes")]
    TooLarge { max_bytes: u64 },
    #[error("invalid plugin archive: {0}")]
    Invalid(String),
}

impl From<PluginArchiveError> for NpmPluginPackageError {
    fn from(error: PluginArchiveError) -> Self {
        match error {
            PluginArchiveError::TooLarge { max_bytes } => Self::TooLarge { max_bytes },
            other => Self::Invalid(other.to_string()),
        }
    }
}

/// Trims and validates an optional plugin description against the maximum byte length.
pub(crate) fn validate_description(
    raw: Option<String>,
) -> Result<Option<String>, NpmPluginPackageError> {
    let description = raw
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());

    if let Some(desc) = &description
        && desc.len() > MAX_DESCRIPTION_LEN
    {
        return Err(NpmPluginPackageError::Invalid(format!(
            "plugin description exceeds {MAX_DESCRIPTION_LEN} bytes"
        )));
    }

    Ok(description)
}

/// Validated metadata and optional server module extracted from a raw npm package tarball.
#[derive(Debug, Clone)]
pub struct NpmPluginPackage {
    pub name: PluginName,
    pub version: PluginVersion,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub server_module: Option<Vec<u8>>,
    pub digest: PluginDigest,
}

impl NpmPluginPackage {
    /// Stream-inspects a raw `npm pack` `.tgz` tarball, validating its `package.json`, tar entry
    /// safety, and built files under `package/dist/files/` without buffering frontend assets in RAM.
    pub fn inspect_reader<R: Read>(
        reader: R,
        digest: PluginDigest,
    ) -> Result<Self, NpmPluginPackageError> {
        Self::inspect_reader_with_limit(reader, digest, MAX_UNCOMPRESSED_BUNDLE_BYTES)
    }

    fn inspect_reader_with_limit<R: Read>(
        reader: R,
        digest: PluginDigest,
        max_uncompressed_bytes: u64,
    ) -> Result<Self, NpmPluginPackageError> {
        let exceeded = Arc::new(AtomicBool::new(false));
        let decoder = GzDecoder::new(reader);

        let bounded = BoundedReader::new(decoder, max_uncompressed_bytes, Arc::clone(&exceeded));
        let mut tar = tar::Archive::new(bounded);

        let mut package_json_bytes: Option<Vec<u8>> = None;
        let mut server_module: Option<Vec<u8>> = None;
        let mut seen_files: HashSet<PluginFilePath> = HashSet::new();
        let mut seen_entries: usize = 0;

        let map_io_err = |error: io::Error| {
            if exceeded.load(Ordering::SeqCst) {
                NpmPluginPackageError::TooLarge {
                    max_bytes: max_uncompressed_bytes,
                }
            } else {
                NpmPluginPackageError::Invalid(error.to_string())
            }
        };

        let entries = tar.entries().map_err(map_io_err)?;

        for entry in entries {
            seen_entries += 1;

            if seen_entries > MAX_ARCHIVE_ENTRIES {
                return Err(NpmPluginPackageError::Invalid(format!(
                    "npm package archive exceeds maximum entry count of {MAX_ARCHIVE_ENTRIES}"
                )));
            }

            let mut entry = entry.map_err(map_io_err)?;
            let entry_type = entry.header().entry_type();

            if entry_type.is_dir() {
                continue;
            }

            if !entry_type.is_file() {
                return Err(NpmPluginPackageError::Invalid(
                    "npm package archive may only contain regular files".to_owned(),
                ));
            }

            let normalized = {
                let raw_path = entry
                    .path()
                    .map_err(|error| NpmPluginPackageError::Invalid(error.to_string()))?;

                let path_str = raw_path.to_str().ok_or_else(|| {
                    NpmPluginPackageError::Invalid("non-UTF-8 path in npm archive".to_owned())
                })?;

                path_str.strip_prefix("./").unwrap_or(path_str).to_owned()
            };

            if normalized == PACKAGE_JSON_PATH {
                let mut buf = Vec::new();
                let mut limited = entry.by_ref().take((MAX_PACKAGE_JSON_BYTES + 1) as u64);

                limited.read_to_end(&mut buf).map_err(map_io_err)?;

                if buf.len() > MAX_PACKAGE_JSON_BYTES {
                    return Err(NpmPluginPackageError::Invalid(format!(
                        "package/package.json exceeds {MAX_PACKAGE_JSON_BYTES} bytes"
                    )));
                }

                if package_json_bytes.replace(buf).is_some() {
                    return Err(NpmPluginPackageError::Invalid(
                        "duplicate package/package.json in archive".to_owned(),
                    ));
                }

                continue;
            }

            let Some(rel) = normalized.strip_prefix(DIST_FILES_PREFIX) else {
                continue;
            };

            if seen_files.len() >= MAX_BUNDLE_FILES {
                return Err(NpmPluginPackageError::Invalid(format!(
                    "plugin archive exceeds maximum file count of {MAX_BUNDLE_FILES}"
                )));
            }

            let file_path = PluginFilePath::new(rel)
                .map_err(|error| NpmPluginPackageError::Invalid(error.to_string()))?;

            if !seen_files.insert(file_path.clone()) {
                return Err(NpmPluginPackageError::Invalid(format!(
                    "duplicate plugin file in archive: {normalized}"
                )));
            }

            if file_path == PluginFilePath::server_module() {
                let mut buf = Vec::new();
                entry.read_to_end(&mut buf).map_err(map_io_err)?;
                server_module = Some(buf);
            }
        }

        let raw_pkg = package_json_bytes.ok_or_else(|| {
            NpmPluginPackageError::Invalid("missing package/package.json in archive".to_owned())
        })?;

        let pkg: PackageJson = serde_json::from_slice(&raw_pkg).map_err(|error| {
            NpmPluginPackageError::Invalid(format!("invalid package.json: {error}"))
        })?;

        let name = PluginName::new(pkg.name)
            .map_err(|error| NpmPluginPackageError::Invalid(error.to_string()))?;

        let version = PluginVersion::new(pkg.version)
            .map_err(|error| NpmPluginPackageError::Invalid(error.to_string()))?;

        let display_name = pkg
            .canopy
            .and_then(|canopy| canopy.display_name)
            .map(|raw| raw.trim().to_owned())
            .filter(|value| !value.is_empty());

        if let Some(label) = &display_name
            && label.len() > MAX_DISPLAY_NAME_LEN
        {
            return Err(NpmPluginPackageError::Invalid(format!(
                "canopy.displayName exceeds {MAX_DISPLAY_NAME_LEN} bytes"
            )));
        }

        let description = validate_description(pkg.description)?;

        if !seen_files.contains(&PluginFilePath::frontend_script()) {
            return Err(NpmPluginPackageError::Invalid(
                "missing built frontend entrypoint (package/dist/files/frontend.js)".to_owned(),
            ));
        }

        Ok(Self {
            name,
            version,
            display_name,
            description,
            server_module,
            digest,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use flate2::{Compression, GzBuilder};

    use super::{super::archive::sha256_digest, *};

    fn build_npm_tgz(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let gz = GzBuilder::new()
            .mtime(0)
            .write(Vec::new(), Compression::default());

        let mut builder = tar::Builder::new(gz);

        for (path, bytes) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            header.set_mtime(0);
            header.set_cksum();

            builder
                .append_data(&mut header, *path, Cursor::new(bytes))
                .unwrap();
        }

        builder.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn inspects_npm_tarball_metadata_and_server_module() {
        let pkg = br#"{
            "name": "@canopy/plugin-chat",
            "version": "1.2.3",
            "description": "Team chat channels",
            "canopy": { "displayName": "Channel" }
        }"#;

        let archive = build_npm_tgz(&[
            ("package/package.json", pkg),
            ("package/README.md", b"# ignored"),
            ("package/dist/files/frontend.js", b"export const ui = 1;"),
            ("package/dist/files/server.js", b"export default {};"),
            ("package/dist/files/assets/logo.svg", b"<svg/>"),
        ]);

        let digest = sha256_digest(&archive);
        let parsed =
            NpmPluginPackage::inspect_reader(Cursor::new(&archive), digest.clone()).unwrap();

        assert_eq!(parsed.name.as_str(), "@canopy/plugin-chat");
        assert_eq!(parsed.version.as_str(), "1.2.3");
        assert_eq!(parsed.display_name.as_deref(), Some("Channel"));
        assert_eq!(parsed.description.as_deref(), Some("Team chat channels"));
        assert_eq!(
            parsed.server_module.as_deref(),
            Some(&b"export default {};"[..])
        );
        assert_eq!(parsed.digest, digest);
    }

    #[test]
    fn rejects_missing_frontend_or_invalid_npm_name() {
        let missing_frontend = build_npm_tgz(&[(
            "package/package.json",
            br#"{"name":"todo","version":"1.0.0"}"#,
        )]);

        let digest = sha256_digest(&missing_frontend);

        assert!(matches!(
            NpmPluginPackage::inspect_reader(Cursor::new(&missing_frontend), digest),
            Err(NpmPluginPackageError::Invalid(_))
        ));

        let invalid_name = build_npm_tgz(&[
            (
                "package/package.json",
                br#"{"name":"canopy/todo","version":"1.0.0"}"#,
            ),
            ("package/dist/files/frontend.js", b"ok"),
        ]);

        let digest = sha256_digest(&invalid_name);

        assert!(matches!(
            NpmPluginPackage::inspect_reader(Cursor::new(&invalid_name), digest),
            Err(NpmPluginPackageError::Invalid(_))
        ));
    }

    #[test]
    fn rejects_symlinks_and_duplicate_files_in_npm_tarball() {
        let gz = GzBuilder::new()
            .mtime(0)
            .write(Vec::new(), Compression::default());

        let mut builder = tar::Builder::new(gz);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_cksum();

        builder
            .append_link(&mut header, "package/dist/files/frontend.js", "/etc/passwd")
            .unwrap();

        let archive = builder.into_inner().unwrap().finish().unwrap();
        let digest = sha256_digest(&archive);

        assert!(matches!(
            NpmPluginPackage::inspect_reader(Cursor::new(&archive), digest),
            Err(NpmPluginPackageError::Invalid(_))
        ));

        let duplicate = build_npm_tgz(&[
            (
                "package/package.json",
                br#"{"name":"demo","version":"1.0.0"}"#,
            ),
            ("package/dist/files/frontend.js", b"first"),
            ("package/dist/files/frontend.js", b"second"),
        ]);

        let digest = sha256_digest(&duplicate);

        assert!(matches!(
            NpmPluginPackage::inspect_reader(Cursor::new(&duplicate), digest),
            Err(NpmPluginPackageError::Invalid(_))
        ));
    }

    #[test]
    fn rejects_oversized_package_json() {
        let huge_pkg = vec![b' '; MAX_PACKAGE_JSON_BYTES + 16];

        let archive = build_npm_tgz(&[
            ("package/package.json", &huge_pkg),
            ("package/dist/files/frontend.js", b"ok"),
        ]);

        let digest = sha256_digest(&archive);

        assert!(matches!(
            NpmPluginPackage::inspect_reader(Cursor::new(&archive), digest),
            Err(NpmPluginPackageError::Invalid(_))
        ));
    }

    #[test]
    fn enforces_uncompressed_limit_even_for_skipped_trailing_assets() {
        let big_asset = vec![b'a'; 8192];

        let archive = build_npm_tgz(&[
            (
                "package/package.json",
                br#"{"name":"demo","version":"1.0.0"}"#,
            ),
            ("package/dist/files/frontend.js", b"export default 1;"),
            ("package/dist/files/assets/big.bin", &big_asset),
        ]);

        let digest = sha256_digest(&archive);

        assert!(matches!(
            NpmPluginPackage::inspect_reader_with_limit(Cursor::new(&archive), digest, 4096),
            Err(NpmPluginPackageError::TooLarge { max_bytes: 4096 })
        ));
    }
}
