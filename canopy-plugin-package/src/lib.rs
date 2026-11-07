//! Canopy's portable OCI package contract and registry transport.
pub mod archive;
pub mod layout;
pub mod registry;

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use oci_client::manifest::{
    IMAGE_LAYER_GZIP_MEDIA_TYPE, OCI_IMAGE_MEDIA_TYPE, OciDescriptor, OciImageManifest,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const ARTIFACT_TYPE: &str = "application/vnd.canopy.plugin.v1";
pub const CONFIG_TYPE: &str = "application/vnd.canopy.plugin.config.v1+json";
pub const RUNTIME: &str = "canopy-dioxus-web-v1";
pub const MAX_METADATA_BYTES: u64 = 1024 * 1024;
pub const MAX_LAYER_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_EXTRACTED_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_ENTRIES: usize = 10_000;
pub const SERVER_COMPONENT_PATH: &str = "_server/plugin.wasm";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PluginConfig {
    pub schema: u32,
    pub name: String,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub runtime: String,
    pub asset_base_path: String,
    pub entrypoint: Entrypoint,
    pub server_component: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Entrypoint {
    pub module: String,
    pub wasm: String,
}

impl PluginConfig {
    pub fn base_path(name: &str, version: &str) -> String {
        format!("/plugins/{name}/{version}/files")
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema == 1 && self.runtime == RUNTIME,
            "unsupported plugin schema or browser runtime"
        );
        for value in [&self.name, &self.version] {
            ensure!(
                !value.is_empty()
                    && value.len() <= 128
                    && value != "."
                    && value != ".."
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-._+".contains(&b)),
                "invalid plugin name or version"
            );
        }
        ensure!(
            self.asset_base_path == Self::base_path(&self.name, &self.version),
            "plugin asset base path does not match its name/version"
        );
        validate_path(&self.entrypoint.module)?;
        validate_path(&self.entrypoint.wasm)?;
        ensure!(
            self.entrypoint.module.ends_with(".js") && self.entrypoint.wasm.ends_with(".wasm"),
            "invalid browser entrypoints"
        );
        ensure!(
            !self.entrypoint.module.starts_with("_server/")
                && !self.entrypoint.wasm.starts_with("_server/"),
            "browser entrypoints cannot use the server directory"
        );
        ensure!(
            self.server_component == SERVER_COMPONENT_PATH,
            "invalid server component path"
        );

        Ok(())
    }

    pub fn required_files(&self) -> impl Iterator<Item = &str> {
        [
            "index.html",
            self.entrypoint.module.as_str(),
            self.entrypoint.wasm.as_str(),
        ]
        .into_iter()
        .chain(std::iter::once(self.server_component.as_str()))
    }
}

pub fn validate_path(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.len() <= 4096
            && !name.starts_with('/')
            && !name.contains(['\\', ':', '\0'])
            && !name.chars().any(char::is_control)
            && name
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != ".."),
        "unsafe plugin path: {name:?}"
    );
    // Keep URL encoding, query delimiters, and fragments out of the package contract.
    ensure!(
        !name.contains(['%', '?', '#']),
        "plugin path contains URL delimiters: {name:?}"
    );
    Ok(())
}

pub fn digest(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

pub fn digest_hex(value: &str) -> Result<&str> {
    let hex = value
        .strip_prefix("sha256:")
        .context("only SHA-256 digests are supported")?;
    ensure!(
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "invalid SHA-256 digest"
    );
    Ok(hex)
}

pub fn verify(bytes: &[u8], descriptor: &OciDescriptor) -> Result<()> {
    digest_hex(&descriptor.digest)?;
    ensure!(
        descriptor.size >= 0 && bytes.len() as u64 == descriptor.size as u64,
        "OCI descriptor size mismatch"
    );
    ensure!(
        digest(bytes) == descriptor.digest,
        "OCI descriptor digest mismatch"
    );
    Ok(())
}

pub fn file_digest(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("sha256:{:x}", hasher.finalize()))
}

pub fn descriptor(bytes: &[u8], media_type: &str) -> OciDescriptor {
    OciDescriptor {
        media_type: media_type.into(),
        digest: digest(bytes),
        size: bytes.len() as i64,
        ..Default::default()
    }
}

pub fn validate_manifest(manifest: &OciImageManifest) -> Result<()> {
    ensure!(
        manifest.schema_version == 2
            && manifest.media_type.as_deref() == Some(OCI_IMAGE_MEDIA_TYPE)
            && manifest.artifact_type.as_deref() == Some(ARTIFACT_TYPE)
            && manifest.config.media_type == CONFIG_TYPE
            && manifest.layers.len() == 1
            && manifest.layers[0].media_type == IMAGE_LAYER_GZIP_MEDIA_TYPE
            && manifest.subject.is_none(),
        "unsupported Canopy OCI manifest"
    );
    for (desc, max) in [
        (&manifest.config, MAX_METADATA_BYTES),
        (&manifest.layers[0], MAX_LAYER_BYTES),
    ] {
        digest_hex(&desc.digest)?;
        ensure!(
            desc.size > 0
                && desc.size as u64 <= max
                && desc.urls.as_ref().is_none_or(|urls| urls.is_empty()),
            "unsupported or oversized OCI descriptor"
        );
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FileRecord {
    pub size: u64,
    pub digest: String,
}
pub type Files = BTreeMap<String, FileRecord>;

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(root: &Path) -> PluginConfig {
        std::fs::create_dir_all(root.join("assets")).unwrap();
        for (name, content) in [
            ("assets/app.js", "export default {}"),
            ("assets/app.wasm", "wasm"),
            ("assets/style.css", "body {}"),
            ("assets/snippets/bootstrap.js", "export const ready = true;"),
            ("index.html", "<html><body>Plugin</body></html>"),
            (SERVER_COMPONENT_PATH, "component"),
        ] {
            std::fs::create_dir_all(root.join(name).parent().unwrap()).unwrap();
            std::fs::write(root.join(name), content).unwrap();
        }
        PluginConfig {
            schema: 1,
            name: "demo".into(),
            version: "1.0.0".into(),
            description: None,
            runtime: RUNTIME.into(),
            asset_base_path: PluginConfig::base_path("demo", "1.0.0"),
            entrypoint: Entrypoint {
                module: "assets/app.js".into(),
                wasm: "assets/app.wasm".into(),
            },
            server_component: SERVER_COMPONENT_PATH.into(),
        }
    }
    #[test]
    fn deterministic_layout_roundtrip() {
        let temp = tempfile::tempdir().unwrap();
        let public = temp.path().join("public");
        let config = fixture(&public);
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        assert_eq!(
            layout::build(&public, &config, &first).unwrap(),
            layout::build(&public, &config, &second).unwrap()
        );
        let (raw, manifest) = layout::read(&first).unwrap();
        assert_eq!(raw, layout::read(&second).unwrap().0);
        let layer = first
            .join("blobs/sha256")
            .join(digest_hex(&manifest.layers[0].digest).unwrap());
        let files = archive::extract(
            &layer,
            &temp.path().join("unpacked"),
            &config,
            MAX_EXTRACTED_BYTES,
        )
        .unwrap();
        assert_eq!(files.len(), 6);
        assert!(files.contains_key("index.html"));
        assert!(files.contains_key("assets/style.css"));
        assert_eq!(
            std::fs::read(temp.path().join("unpacked/index.html")).unwrap(),
            std::fs::read(public.join("index.html")).unwrap()
        );
        assert_eq!(
            std::fs::read(temp.path().join("unpacked/assets/snippets/bootstrap.js")).unwrap(),
            std::fs::read(public.join("assets/snippets/bootstrap.js")).unwrap()
        );
        assert!(layout::build(&public, &config, &first).is_err());
    }
    #[test]
    fn declared_server_component_is_required_and_uses_a_reserved_path() {
        let temp = tempfile::tempdir().unwrap();
        let public = temp.path().join("public");
        let mut config = fixture(&public);
        std::fs::remove_file(public.join(SERVER_COMPONENT_PATH)).unwrap();
        let browser_layer = temp.path().join("browser-only.tar.gz");
        let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(
            std::fs::File::create(&browser_layer).unwrap(),
            flate2::Compression::default(),
        ));
        for path in config
            .required_files()
            .filter(|path| *path != SERVER_COMPONENT_PATH)
        {
            archive
                .append_path_with_name(public.join(path), path)
                .unwrap();
        }
        archive.into_inner().unwrap().finish().unwrap();

        assert!(layout::build(&public, &config, &temp.path().join("missing-server")).is_err());
        assert!(
            archive::extract(
                &browser_layer,
                &temp.path().join("missing-extracted-server"),
                &config,
                MAX_EXTRACTED_BYTES
            )
            .is_err()
        );

        std::fs::create_dir_all(public.join("_server")).unwrap();
        std::fs::write(public.join(SERVER_COMPONENT_PATH), b"component bytes").unwrap();
        let server_layout = temp.path().join("server-layout");
        layout::build(&public, &config, &server_layout).unwrap();
        let (_, manifest) = layout::read(&server_layout).unwrap();
        let server_layer = server_layout
            .join("blobs/sha256")
            .join(digest_hex(&manifest.layers[0].digest).unwrap());
        let files = archive::extract(
            &server_layer,
            &temp.path().join("server-extracted"),
            &config,
            MAX_EXTRACTED_BYTES,
        )
        .unwrap();
        assert!(files.contains_key(SERVER_COMPONENT_PATH));

        config.server_component = "assets/app.wasm".into();
        assert!(config.validate().is_err());
    }

    #[test]
    fn bundles_without_html_are_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let public = temp.path().join("public");
        let config = fixture(&public);
        std::fs::remove_file(public.join("index.html")).unwrap();
        assert!(
            layout::build(&public, &config, &temp.path().join("layout"))
                .unwrap_err()
                .to_string()
                .contains("missing plugin entrypoint: index.html")
        );
        // A legacy layer can have valid JS/Wasm but no document.
        let layer = temp.path().join("legacy.tar.gz");
        let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(
            std::fs::File::create(&layer).unwrap(),
            flate2::Compression::default(),
        ));
        for name in [&config.entrypoint.module, &config.entrypoint.wasm] {
            archive
                .append_path_with_name(public.join(name), name)
                .unwrap();
        }
        archive.into_inner().unwrap().finish().unwrap();
        assert!(
            archive::extract(
                &layer,
                &temp.path().join("unpacked"),
                &config,
                MAX_EXTRACTED_BYTES
            )
            .unwrap_err()
            .to_string()
            .contains("missing extracted entrypoint: index.html")
        );
    }
    #[test]
    fn corruption_limits_and_contract_are_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let public = temp.path().join("public");
        let mut config = fixture(&public);
        let output = temp.path().join("layout");
        layout::build(&public, &config, &output).unwrap();
        let (_, manifest) = layout::read(&output).unwrap();
        let layer = output
            .join("blobs/sha256")
            .join(digest_hex(&manifest.layers[0].digest).unwrap());
        assert!(archive::extract(&layer, &temp.path().join("small"), &config, 1).is_err());
        let mut damaged = std::fs::read(&layer).unwrap();
        let crc = damaged.len() - 8;
        damaged[crc] ^= 1;
        let bad_gzip = temp.path().join("bad-gzip");
        std::fs::write(&bad_gzip, &damaged).unwrap();
        assert!(
            archive::extract(
                &bad_gzip,
                &temp.path().join("bad-crc"),
                &config,
                MAX_EXTRACTED_BYTES
            )
            .is_err()
        );
        damaged.truncate(damaged.len() - 8);
        std::fs::write(&bad_gzip, &damaged).unwrap();
        assert!(
            archive::extract(
                &bad_gzip,
                &temp.path().join("truncated"),
                &config,
                MAX_EXTRACTED_BYTES
            )
            .is_err()
        );
        std::fs::write(&layer, "corrupt").unwrap();
        assert!(layout::read_blob(&output, &manifest.layers[0], MAX_LAYER_BYTES).is_err());
        config.asset_base_path = "/other".into();
        assert!(config.validate().is_err());
        for name in [
            "../escape",
            "/absolute",
            "C:/file",
            "a//b",
            "a/./b",
            "a\\b",
            "a%2fb",
            "a?b",
            "a#b",
        ] {
            assert!(validate_path(name).is_err(), "{name}");
        }
        assert!(digest_hex("sha256:../escape").is_err());
    }
    #[test]
    fn archive_duplicates_links_and_missing_entrypoints_are_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let config = fixture(&temp.path().join("public"));
        for (index, (name, kind, count)) in [
            ("assets/app.js", tar::EntryType::Regular, 2),
            ("assets/app.js", tar::EntryType::Symlink, 1),
            ("assets/app.js", tar::EntryType::Link, 1),
            ("assets/app.js", tar::EntryType::Regular, 1), // missing Wasm
            ("../outside", tar::EntryType::Regular, 1),
            ("/absolute", tar::EntryType::Regular, 1),
        ]
        .into_iter()
        .enumerate()
        {
            let layer = temp.path().join(format!("{index}.tgz"));
            let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(
                std::fs::File::create(&layer).unwrap(),
                flate2::Compression::default(),
            ));
            for _ in 0..count {
                let mut header = tar::Header::new_gnu();
                header.set_mode(0o644);
                header.set_size(0);
                header.set_entry_type(kind);
                if kind.is_symlink() || kind.is_hard_link() {
                    header.set_link_name("../../outside").unwrap();
                }
                // Write the raw name so tar's builder cannot sanitize attack paths.
                header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
                header.set_cksum();
                archive.append(&header, std::io::empty()).unwrap();
            }
            archive.into_inner().unwrap().finish().unwrap();
            assert!(
                archive::extract(
                    &layer,
                    &temp.path().join(format!("out-{index}")),
                    &config,
                    MAX_EXTRACTED_BYTES
                )
                .is_err()
            );
        }
    }
    #[cfg(unix)]
    #[test]
    fn builder_rejects_symlinks() {
        let temp = tempfile::tempdir().unwrap();
        let public = temp.path().join("public");
        let config = fixture(&public);
        std::os::unix::fs::symlink("assets/app.js", public.join("link")).unwrap();
        assert!(layout::build(&public, &config, &temp.path().join("layout")).is_err());
    }
}
