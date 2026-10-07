use crate::{
    MAX_LAYER_BYTES, MAX_METADATA_BYTES, PluginConfig, digest, digest_hex, layout,
    validate_manifest,
};
use anyhow::{Context, Result, ensure};
use futures_util::StreamExt;
use oci_client::{
    Client, Reference,
    client::{ClientConfig, ClientProtocol},
    errors::OciDistributionError,
    manifest::{OCI_IMAGE_MEDIA_TYPE, OciDescriptor, OciImageManifest},
    secrets::RegistryAuth,
};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

pub fn reference(value: &str) -> Result<Reference> {
    let host = value.split('/').next().context("missing registry")?;
    ensure!(
        value.contains('/') && (host.contains('.') || host.contains(':') || host == "localhost"),
        "use a fully qualified OCI reference with a registry host"
    );
    let reference: Reference = value.parse().context("invalid OCI reference")?;
    if let Some(digest) = reference.digest() {
        digest_hex(digest)?;
    }
    Ok(reference)
}

pub fn client(http_hosts: Vec<String>) -> Client {
    Client::new(ClientConfig {
        protocol: ClientProtocol::HttpsExcept(http_hosts),
        connect_timeout: Some(Duration::from_secs(10)),
        read_timeout: Some(Duration::from_secs(30)),
        platform_resolver: None,
        ..Default::default()
    })
}

/// Only connectivity/read failures permit offline fallback, never HTTP rejection.
pub fn is_transport(error: &anyhow::Error) -> bool {
    error.chain().filter_map(|cause| cause.downcast_ref::<OciDistributionError>()).any(|error| {
        matches!(error, OciDistributionError::RequestError(request) if request.is_connect() || request.is_timeout() || request.is_body())
    })
}

pub async fn resolve(client: &Client, source: &Reference) -> Result<(String, OciImageManifest)> {
    let (raw, reported) = client
        .pull_manifest_raw(source, &RegistryAuth::Anonymous, &[OCI_IMAGE_MEDIA_TYPE])
        .await?;
    ensure!(
        raw.len() as u64 <= MAX_METADATA_BYTES,
        "manifest exceeds size limit"
    );
    let actual = digest(&raw);
    ensure!(
        actual == reported && source.digest().is_none_or(|wanted| wanted == actual),
        "manifest digest mismatch"
    );
    let manifest: OciImageManifest = serde_json::from_slice(&raw)?;
    validate_manifest(&manifest)?;
    Ok((actual, manifest))
}

pub fn pinned(source: &Reference, digest: &str) -> Result<Reference> {
    reference(&format!(
        "{}/{}@{digest}",
        source.registry(),
        source.repository()
    ))
}

async fn blob(
    client: &Client,
    source: &Reference,
    desc: &OciDescriptor,
    path: &Path,
    max: u64,
) -> Result<()> {
    ensure!(
        desc.size > 0 && desc.size as u64 <= max,
        "oversized registry blob"
    );
    let mut stream = client.pull_blob_stream(source, desc).await?;
    if let Some(size) = stream.content_length {
        ensure!(size == desc.size as u64, "blob Content-Length mismatch");
    }
    let mut file = tokio::fs::File::create(path).await?;
    let mut size = 0u64;
    let mut hasher = Sha256::new();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk?;
        size = size
            .checked_add(bytes.len() as u64)
            .context("download size overflow")?;
        ensure!(size <= desc.size as u64, "download exceeds descriptor size");
        hasher.update(&bytes);
        file.write_all(&bytes).await?;
    }
    ensure!(
        size == desc.size as u64 && format!("sha256:{:x}", hasher.finalize()) == desc.digest,
        "download digest or size mismatch"
    );
    file.flush().await?;
    Ok(())
}

pub async fn download(
    client: &Client,
    source: &Reference,
    manifest: &OciImageManifest,
    temporary: &Path,
) -> Result<PluginConfig> {
    validate_manifest(manifest)?;
    let config_path = temporary.join("config.json");
    blob(
        client,
        source,
        &manifest.config,
        &config_path,
        MAX_METADATA_BYTES,
    )
    .await?;
    let config: PluginConfig = serde_json::from_slice(&tokio::fs::read(config_path).await?)?;
    config.validate()?;
    blob(
        client,
        source,
        &manifest.layers[0],
        &temporary.join("assets.tar.gz"),
        MAX_LAYER_BYTES,
    )
    .await?;
    Ok(config)
}

pub async fn push(path: &Path, destination: &str, plain_http: bool) -> Result<String> {
    let reference = reference(destination)?;
    ensure!(
        reference.digest().is_none(),
        "push destination must be a tag reference"
    );
    let client = client(if plain_http {
        vec![reference.registry().into()]
    } else {
        vec![]
    });
    let (raw, manifest) = layout::read(path)?;
    // Validate the extracted contract before publishing any blobs.
    let layer = layout::read_blob(path, &manifest.layers[0], MAX_LAYER_BYTES)?;
    let config_bytes = layout::read_blob(path, &manifest.config, MAX_METADATA_BYTES)?;
    let config: PluginConfig = serde_json::from_slice(&config_bytes)?;
    let temporary = tempfile::tempdir()?;
    std::fs::write(temporary.path().join("assets.tar.gz"), &layer)?;
    crate::archive::extract(
        &temporary.path().join("assets.tar.gz"),
        &temporary.path().join("files"),
        &config,
        crate::MAX_EXTRACTED_BYTES,
    )?;
    client
        .store_auth_if_needed(reference.resolve_registry(), &RegistryAuth::Anonymous)
        .await;
    client
        .push_blob(&reference, config_bytes, &manifest.config.digest)
        .await?;
    client
        .push_blob(&reference, layer, &manifest.layers[0].digest)
        .await?;
    client
        .push_manifest_raw(&reference, raw.clone(), OCI_IMAGE_MEDIA_TYPE.parse()?)
        .await?;
    Ok(format!(
        "{}/{}@{}",
        reference.registry(),
        reference.repository(),
        digest(&raw)
    ))
}
