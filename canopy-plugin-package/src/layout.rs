use crate::{
    ARTIFACT_TYPE, CONFIG_TYPE, MAX_METADATA_BYTES, PluginConfig, archive, descriptor, digest_hex,
    file_digest, validate_manifest, verify,
};
use anyhow::{Context, Result, ensure};
use oci_client::manifest::{
    IMAGE_LAYER_GZIP_MEDIA_TYPE, OCI_IMAGE_MEDIA_TYPE, OciDescriptor, OciImageManifest,
};
use std::path::Path;

/// Publish a fresh directory only after every blob and the index are complete.
/// Refuse to overwrite an existing layout; --output selects a new destination.
pub fn build(public: &Path, config: &PluginConfig, output: &Path) -> Result<String> {
    config.validate()?;
    ensure!(
        !output.exists(),
        "OCI layout already exists: {}; choose a new --output directory",
        output.display()
    );
    let parent = output.parent().context("layout output parent")?;
    std::fs::create_dir_all(parent)?;
    let temporary = tempfile::tempdir_in(parent)?;
    let blobs = temporary.path().join("blobs/sha256");
    std::fs::create_dir_all(&blobs)?;
    let layer_path = temporary.path().join("assets.tar.gz");
    archive::pack(public, config, &layer_path)?;
    let layer_digest = file_digest(&layer_path)?;
    let layer = OciDescriptor {
        media_type: IMAGE_LAYER_GZIP_MEDIA_TYPE.into(),
        digest: layer_digest.clone(),
        size: std::fs::metadata(&layer_path)?.len() as i64,
        annotations: Some(std::collections::BTreeMap::from([(
            "org.opencontainers.image.title".into(),
            "assets.tar.gz".into(),
        )])),
        ..Default::default()
    };
    std::fs::rename(&layer_path, blobs.join(digest_hex(&layer_digest)?))?;
    let config_bytes = serde_json::to_vec(config)?;
    ensure!(
        config_bytes.len() as u64 <= MAX_METADATA_BYTES,
        "plugin config exceeds size limit"
    );
    let config_descriptor = descriptor(&config_bytes, CONFIG_TYPE);
    std::fs::write(
        blobs.join(digest_hex(&config_descriptor.digest)?),
        config_bytes,
    )?;
    let manifest = OciImageManifest {
        schema_version: 2,
        media_type: Some(OCI_IMAGE_MEDIA_TYPE.into()),
        artifact_type: Some(ARTIFACT_TYPE.into()),
        config: config_descriptor,
        layers: vec![layer],
        ..Default::default()
    };
    let bytes = serde_json::to_vec(&manifest)?;
    let root = descriptor(&bytes, OCI_IMAGE_MEDIA_TYPE);
    std::fs::write(blobs.join(digest_hex(&root.digest)?), bytes)?;
    std::fs::write(
        temporary.path().join("oci-layout"),
        br#"{"imageLayoutVersion":"1.0.0"}"#,
    )?;
    let mut indexed = root.clone();
    indexed.annotations = Some(std::collections::BTreeMap::from([(
        "org.opencontainers.image.ref.name".into(),
        config.version.clone(),
    )]));
    std::fs::write(
        temporary.path().join("index.json"),
        serde_json::to_vec(
            &serde_json::json!({"schemaVersion":2,"mediaType":"application/vnd.oci.image.index.v1+json","manifests":[indexed]}),
        )?,
    )?;
    std::fs::rename(temporary.path(), output).context("publish OCI layout")?;
    Ok(root.digest)
}

pub fn read(output: &Path) -> Result<(Vec<u8>, OciImageManifest)> {
    let layout: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output.join("oci-layout"))?)?;
    ensure!(
        layout["imageLayoutVersion"] == "1.0.0",
        "unsupported OCI layout version"
    );
    let index: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output.join("index.json"))?)?;
    let roots = index["manifests"]
        .as_array()
        .context("missing layout manifests")?;
    ensure!(
        index["schemaVersion"] == 2 && roots.len() == 1,
        "layout must contain exactly one plugin manifest"
    );
    let desc: OciDescriptor = serde_json::from_value(roots[0].clone())?;
    let bytes = read_blob(output, &desc, MAX_METADATA_BYTES)?;
    let manifest: OciImageManifest = serde_json::from_slice(&bytes)?;
    validate_manifest(&manifest)?;
    let config: PluginConfig =
        serde_json::from_slice(&read_blob(output, &manifest.config, MAX_METADATA_BYTES)?)?;
    config.validate()?;
    Ok((bytes, manifest))
}

pub fn read_blob(layout: &Path, descriptor: &OciDescriptor, max: u64) -> Result<Vec<u8>> {
    ensure!(
        descriptor.size >= 0 && descriptor.size as u64 <= max,
        "oversized layout blob"
    );
    let path = layout
        .join("blobs/sha256")
        .join(digest_hex(&descriptor.digest)?);
    ensure!(
        std::fs::metadata(&path)?.len() == descriptor.size as u64,
        "layout blob size mismatch"
    );
    let bytes = std::fs::read(path)?;
    verify(&bytes, descriptor)?;
    Ok(bytes)
}
