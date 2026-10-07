use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::Path;

use crate::{
    FileRecord, Files, MAX_ENTRIES, MAX_EXTRACTED_BYTES, MAX_LAYER_BYTES, PluginConfig,
    file_digest, validate_path,
};
use anyhow::{Context, Result, ensure};
use flate2::{Compression, GzBuilder, read::GzDecoder};
use walkdir::WalkDir;

pub fn pack(public: &Path, config: &PluginConfig, output: &Path) -> Result<()> {
    config.validate()?;
    let metadata = std::fs::symlink_metadata(public)?;
    ensure!(
        metadata.is_dir() && !metadata.file_type().is_symlink(),
        "public output must be a regular directory"
    );
    let mut files = BTreeMap::new();
    let mut bytes = 0u64;
    for entry in WalkDir::new(public).follow_links(false).min_depth(1) {
        let entry = entry?;
        ensure!(
            entry.file_type().is_file() || entry.file_type().is_dir(),
            "unsupported file or symlink in build output"
        );
        let name = entry
            .path()
            .strip_prefix(public)?
            .to_str()
            .context("non-UTF8 asset path")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        validate_path(&name)?;
        if name == "index.html" {
            continue;
        }
        if entry.file_type().is_file() {
            bytes = bytes
                .checked_add(entry.metadata()?.len())
                .context("asset size overflow")?;
            ensure!(
                bytes <= MAX_EXTRACTED_BYTES && files.len() < MAX_ENTRIES,
                "plugin exceeds packaging limits"
            );
            files.insert(name, entry.into_path());
        }
    }
    for entry in [&config.entrypoint.module, &config.entrypoint.wasm] {
        ensure!(
            files.contains_key(entry),
            "missing plugin entrypoint: {entry}"
        );
    }
    let compressed = GzBuilder::new()
        .mtime(0)
        .write(std::fs::File::create(output)?, Compression::default());
    let mut archive = tar::Builder::new(compressed);
    for (name, path) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(std::fs::metadata(&path)?.len());
        header.set_mode(0o644);
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(0);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_cksum();
        archive.append_data(&mut header, name, std::fs::File::open(path)?)?;
    }
    archive.into_inner()?.finish()?.sync_all()?;
    ensure!(
        std::fs::metadata(output)?.len() <= MAX_LAYER_BYTES,
        "compressed plugin exceeds packaging limit"
    );
    Ok(())
}

/// Extract only ordinary files/directories. Never apply tar permissions or links.
pub fn extract(
    layer: &Path,
    destination: &Path,
    config: &PluginConfig,
    max_bytes: u64,
) -> Result<Files> {
    config.validate()?;
    std::fs::create_dir_all(destination)?;
    let mut archive = tar::Archive::new(GzDecoder::new(std::fs::File::open(layer)?));
    let mut names = BTreeSet::new();
    let mut files = Files::new();
    let mut total = 0u64;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let raw = entry.path_bytes();
        let name = std::str::from_utf8(&raw)
            .context("non-UTF8 archive path")?
            .to_owned();
        let kind = entry.header().entry_type();
        let name = if kind.is_dir() {
            name.trim_end_matches('/').to_owned()
        } else {
            name
        };
        validate_path(&name)?;
        ensure!(
            name != "index.html",
            "developer index.html is not part of a Canopy bundle"
        );
        ensure!(
            names.len() < MAX_ENTRIES && names.insert(name.clone()),
            "duplicate archive path or too many entries"
        );
        ensure!(
            kind.is_file() || kind.is_dir(),
            "unsupported archive entry: {name}"
        );
        let path = destination.join(&name);
        if kind.is_dir() {
            std::fs::create_dir_all(path)?;
            continue;
        }
        let size = entry.size();
        total = total.checked_add(size).context("archive size overflow")?;
        ensure!(
            total <= max_bytes.min(MAX_EXTRACTED_BYTES),
            "extracted plugin exceeds size limit"
        );
        std::fs::create_dir_all(path.parent().context("asset parent")?)?;
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        ensure!(
            std::io::copy(&mut entry, &mut output)? == size,
            "truncated archive entry"
        );
        output.flush()?;
        files.insert(
            name,
            FileRecord {
                size,
                digest: file_digest(&path)?,
            },
        );
    }
    // Drain the gzip stream to validate its trailer/CRC, including after tar EOF.
    let mut decoder = archive.into_inner();
    let mut remaining = Vec::new();
    std::io::Read::by_ref(&mut decoder)
        .take(1024 * 1024 + 1)
        .read_to_end(&mut remaining)?;
    ensure!(
        remaining.len() <= 1024 * 1024 && remaining.iter().all(|b| *b == 0),
        "unexpected trailing archive content"
    );
    for entry in [&config.entrypoint.module, &config.entrypoint.wasm] {
        ensure!(
            files.contains_key(entry),
            "missing extracted entrypoint: {entry}"
        );
    }
    Ok(files)
}
