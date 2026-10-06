use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Write;
use std::path::{Component, Path};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;
use zip::write::SimpleFileOptions;

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Manifest {
    pub schema: u32,
    pub name: String,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub runtime: String,
    pub entrypoint: Entrypoint,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Entrypoint {
    pub module: String,
    pub wasm: String,
}

#[derive(Deserialize)]
struct DioxusManifest {
    cli_version: String,
    assets: BTreeMap<String, Vec<DioxusAsset>>,
}

#[derive(Deserialize)]
struct DioxusAsset {
    bundled_path: String,
}

pub(crate) fn resolve_entrypoint(platform_dir: &Path, bin: &str) -> Result<Entrypoint> {
    let path = platform_dir.join(".manifest.json");
    let manifest: DioxusManifest =
        serde_json::from_reader(File::open(&path).with_context(|| {
            format!(
                "open Dioxus build manifest {}; expected CLI 0.7 release-web output",
                path.display()
            )
        })?)
        .context("parse Dioxus build manifest")?;
    ensure!(
        manifest.cli_version.starts_with("0.7."),
        "unsupported Dioxus build manifest version"
    );
    let public = platform_dir.join("public");
    let source = public.join("wasm");
    let resolve = |source_path: &Path| -> Result<String> {
        // Dioxus identifies the main glue/Wasm by their original absolute source
        // paths and maps them to hashed filenames. Extra assets are irrelevant.
        let source_path_normalized = crate::paths::normalize(source_path)?;
        let mut matches = Vec::new();
        for (path, entries) in &manifest.assets {
            if crate::paths::normalize(Path::new(path))? == source_path_normalized {
                matches.push(entries);
            }
        }
        ensure!(
            matches.len() <= 1,
            "ambiguous Dioxus source artifact {}",
            source_path.display()
        );
        let entries = matches.first().copied().with_context(|| {
            format!(
                "Dioxus manifest has no main artifact {}",
                source_path.display()
            )
        })?;
        ensure!(
            entries.len() == 1,
            "ambiguous Dioxus entrypoint {}",
            source_path.display()
        );
        validate_archive_path(&entries[0].bundled_path)?;
        let path = format!("assets/{}", entries[0].bundled_path);
        ensure!(
            public.join(&path).is_file(),
            "Dioxus entrypoint is missing: {path}"
        );
        Ok(path)
    };
    Ok(Entrypoint {
        module: resolve(&source.join(bin).with_extension("js"))?,
        wasm: resolve(&source.join(format!("{bin}_bg")).with_extension("wasm"))?,
    })
}

pub(crate) fn package(public: &Path, manifest: &Manifest, output: &Path) -> Result<()> {
    let metadata = std::fs::symlink_metadata(public).context("inspect Dioxus public directory")?;
    ensure!(
        metadata.is_dir() && !metadata.file_type().is_symlink(),
        "Dioxus public output must be a regular directory"
    );
    let mut files = BTreeMap::new();
    for entry in WalkDir::new(public).follow_links(false).min_depth(1) {
        let entry = entry.context("read Dioxus public output")?;
        let kind = entry.file_type();
        ensure!(
            kind.is_dir() || kind.is_file(),
            "unsupported file or symlink in build output: {}",
            entry.path().display()
        );
        let name = archive_path(entry.path().strip_prefix(public)?)?;
        if name == "index.html" {
            ensure!(kind.is_file(), "index.html must be a file");
            continue;
        }
        ensure!(
            name != "manifest.json",
            "build output conflicts with generated manifest.json"
        );
        if kind.is_file() {
            files.insert(name, entry.into_path());
        }
    }
    for name in [&manifest.entrypoint.module, &manifest.entrypoint.wasm] {
        validate_archive_path(name)?;
        ensure!(
            files.contains_key(name),
            "archive entrypoint is missing: {name}"
        );
    }

    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent).context("create archive output directory")?;
    let mut temporary =
        tempfile::NamedTempFile::new_in(parent).context("create temporary archive")?;
    {
        let mut archive = zip::ZipWriter::new(temporary.as_file_mut());
        let options = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .last_modified_time(zip::DateTime::default())
            .unix_permissions(0o644);
        let manifest_bytes = serde_json::to_vec_pretty(manifest)?;
        let mut names: BTreeSet<_> = files.keys().map(String::as_str).collect();
        names.insert("manifest.json");
        for name in names {
            archive.start_file(name, options)?;
            if name == "manifest.json" {
                archive.write_all(&manifest_bytes)?;
                archive.write_all(b"\n")?;
            } else {
                let mut input = File::open(&files[name])
                    .with_context(|| format!("read archive file {name}"))?;
                std::io::copy(&mut input, &mut archive)?;
            }
        }
        archive.finish().context("finish .canopy ZIP archive")?;
    }
    temporary
        .as_file()
        .sync_all()
        .context("flush .canopy ZIP archive")?;
    temporary
        .persist(output)
        .with_context(|| format!("publish archive {}", output.display()))?;
    Ok(())
}

fn archive_path(path: &Path) -> Result<String> {
    let parts = path
        .components()
        .map(|part| match part {
            Component::Normal(name) => name.to_str().context("archive paths must be UTF-8"),
            _ => anyhow::bail!("archive path must be relative without traversal"),
        })
        .collect::<Result<Vec<_>>>()?;
    let name = parts.join("/");
    validate_archive_path(&name)?;
    Ok(name)
}

fn validate_archive_path(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty() && !name.starts_with('/') && !name.contains(['\\', ':', '\0']),
        "unsafe archive path: {name:?}"
    );
    ensure!(
        name.split('/')
            .all(|part| !part.is_empty() && part != "." && part != ".."),
        "unsafe archive path: {name:?}"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn manifest() -> Manifest {
        Manifest {
            schema: 1,
            name: "demo".into(),
            version: "1.2.3".into(),
            description: None,
            runtime: "canopy-dioxus-web-v1".into(),
            entrypoint: Entrypoint {
                module: "assets/demo-hash.js".into(),
                wasm: "assets/demo_bg-hash.wasm".into(),
            },
        }
    }

    fn fixture(public: &Path) {
        std::fs::create_dir_all(public.join("assets")).unwrap();
        std::fs::create_dir_all(public.join("wasm/snippets/sdk")).unwrap();
        for (name, bytes) in [
            ("index.html", "<html>excluded</html>"),
            ("assets/demo-hash.js", "export default function init() {}"),
            ("assets/demo_bg-hash.wasm", "wasm"),
            ("assets/style.css", "body {}"),
            ("wasm/snippets/sdk/inline0.js", "export function rpc() {}"),
        ] {
            std::fs::write(public.join(name), bytes).unwrap();
        }
    }

    #[test]
    fn archive_preserves_assets_and_is_repeatable() {
        let temp = tempfile::tempdir().unwrap();
        let public = temp.path().join("public");
        fixture(&public);
        let first = temp.path().join("first.canopy");
        let second = temp.path().join("second.canopy");
        let mut expected = manifest();
        expected.description = Some("Example browser plugin".into());
        package(&public, &expected, &first).unwrap();
        package(&public, &expected, &second).unwrap();
        assert_eq!(
            std::fs::read(&first).unwrap(),
            std::fs::read(&second).unwrap()
        );
        let mut archive = zip::ZipArchive::new(File::open(first).unwrap()).unwrap();
        let names: Vec<_> = archive.file_names().map(str::to_owned).collect();
        assert_eq!(
            names,
            [
                "assets/demo-hash.js",
                "assets/demo_bg-hash.wasm",
                "assets/style.css",
                "manifest.json",
                "wasm/snippets/sdk/inline0.js"
            ]
        );
        let mut bytes = Vec::new();
        archive
            .by_name("manifest.json")
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<Manifest>(&bytes).unwrap(),
            expected
        );
        assert!(archive.by_name("index.html").is_err());
    }

    #[test]
    fn failures_preserve_existing_archive_and_success_replaces_it() {
        let temp = tempfile::tempdir().unwrap();
        let public = temp.path().join("public");
        fixture(&public);
        let output = temp.path().join("demo.canopy");
        std::fs::write(&output, "previous").unwrap();
        std::fs::write(public.join("manifest.json"), "conflict").unwrap();
        assert!(package(&public, &manifest(), &output).is_err());
        assert_eq!(std::fs::read(&output).unwrap(), b"previous");
        std::fs::remove_file(public.join("manifest.json")).unwrap();
        std::fs::remove_file(public.join("assets/demo_bg-hash.wasm")).unwrap();
        assert!(package(&public, &manifest(), &output).is_err());
        assert_eq!(std::fs::read(&output).unwrap(), b"previous");
        fixture(&public);
        package(&public, &manifest(), &output).unwrap();
        assert!(zip::ZipArchive::new(File::open(&output).unwrap()).is_ok());
    }

    #[test]
    fn reject_unsafe_paths() {
        for name in [
            "",
            "/absolute",
            "../escape",
            "assets/../escape",
            "assets/./a",
            "assets//a",
            "C:/file",
            "assets\\file",
            "assets/\0file",
        ] {
            assert!(validate_archive_path(name).is_err(), "{name:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn reject_symlinks_and_unsafe_filenames() {
        let temp = tempfile::tempdir().unwrap();
        let public = temp.path().join("public");
        fixture(&public);
        std::os::unix::fs::symlink("index.html", public.join("link")).unwrap();
        assert!(package(&public, &manifest(), &temp.path().join("demo.canopy")).is_err());
        std::fs::remove_file(public.join("link")).unwrap();
        std::fs::write(public.join("bad\\name"), "bad").unwrap();
        assert!(package(&public, &manifest(), &temp.path().join("demo.canopy")).is_err());
    }

    #[test]
    fn resolve_current_hashed_entrypoints_from_dioxus_manifest() {
        let temp = tempfile::tempdir().unwrap();
        let public = temp.path().join("public");
        fixture(&public);
        std::fs::write(public.join("assets/demo-old.js"), "stale").unwrap();
        let data = serde_json::json!({
            "cli_version": "0.7.10 (build)",
            "assets": {
                public.join("wasm/demo.js").to_str().unwrap(): [{"bundled_path": "demo-hash.js"}],
                public.join("wasm/demo_bg.wasm").to_str().unwrap(): [{"bundled_path": "demo_bg-hash.wasm"}],
            }
        });
        std::fs::write(
            temp.path().join(".manifest.json"),
            serde_json::to_vec(&data).unwrap(),
        )
        .unwrap();
        assert_eq!(
            resolve_entrypoint(temp.path(), "demo").unwrap(),
            manifest().entrypoint
        );
        assert!(resolve_entrypoint(temp.path(), "missing").is_err());
        std::fs::remove_file(public.join("assets/demo_bg-hash.wasm")).unwrap();
        assert!(resolve_entrypoint(temp.path(), "demo").is_err());
    }
}
