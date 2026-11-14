use std::path::{Component, Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use cargo_metadata::{Metadata, MetadataCommand, Package, Target, TargetKind};

use crate::BuildArgs;
use crate::publish::BuildManifest;
use canopy_plugin_registry::{PluginFilePath, PluginName};

struct Project {
    name: String,
    version: String,
    server: String,
    bin: String,
    directory: PathBuf,
    target_directory: PathBuf,
}

pub(crate) fn build(args: &BuildArgs) -> Result<PathBuf> {
    build_with_dx(args, Path::new("dx"))
}

fn build_with_dx(args: &BuildArgs, dx: &Path) -> Result<PathBuf> {
    let invocation_dir = std::env::current_dir().context("resolve working directory")?;
    let project = resolve_project(args)?;
    check_dx(dx)?;
    let name = PluginName::new(&args.name)?;
    let base_path = format!("/plugins/{}/{}/files", name, project.version);
    let output = args.output.as_ref().map_or_else(
        || {
            project
                .target_directory
                .join(format!("{}-{}.plugin", project.name, project.version))
        },
        |path| invocation_dir.join(path),
    );

    let output = crate::paths::normalize(&output)?;
    ensure!(
        !output.exists() && !output.is_symlink(),
        "output directory already exists: {}",
        output.display()
    );

    // These paths are the Dioxus CLI 0.7 release-web layout. Use Cargo's resolved
    // target directory so CARGO_TARGET_DIR and workspace configuration are honored.
    let platform_dir = project
        .target_directory
        .join("dx")
        .join(&project.bin)
        .join("release/web");
    let public = platform_dir.join("public");
    ensure!(
        !output.starts_with(crate::paths::normalize(&public)?),
        "plugin output must be outside the Dioxus public directory"
    );

    clean_public(&project.target_directory, &public)?;

    println!(
        "Building {}@{} with Dioxus...",
        project.name, project.version
    );

    let status = Command::new(dx)
        .current_dir(&project.directory)
        .args([
            "build",
            "--web",
            "--release",
            "--fullstack",
            "false",
            "--no-default-features",
            "--features",
            "web",
            "--package",
        ])
        .arg(&project.name)
        .arg("--bin")
        .arg(&project.bin)
        .arg("--base-path")
        .arg(&base_path)
        .status()
        .context(
            "run dx build; install dioxus-cli 0.7.x and the wasm32-unknown-unknown Rust target",
        )?;
    ensure!(
        status.success(),
        "dx build failed ({status}); no plugin directory was written"
    );

    let entrypoint = crate::package::resolve_entrypoint(&platform_dir, &project.bin)?;
    ensure!(
        public.join("index.html").is_file(),
        "browser build is missing index.html"
    );

    ensure!(
        public.join(&entrypoint.module).is_file() && public.join(&entrypoint.wasm).is_file(),
        "browser build is missing its entrypoints"
    );

    build_server_component(&project, &public)?;

    let manifest = BuildManifest {
        name: name.to_string(),
        version: project.version,
    };

    write_output(&public, &manifest, &output)?;

    Ok(output)
}

fn write_output(public: &Path, manifest: &BuildManifest, output: &Path) -> Result<()> {
    ensure!(
        !output.exists() && !output.is_symlink(),
        "output directory already exists"
    );

    let parent = output.parent().context("output directory parent")?;
    std::fs::create_dir_all(parent)?;

    let staging = tempfile::tempdir_in(parent)?;
    let destination = staging.path().join("files");
    std::fs::create_dir_all(&destination)?;

    for (path, source) in crate::publish::files(public)? {
        let target = destination.join(path.as_path());
        std::fs::create_dir_all(target.parent().context("plugin file parent")?)?;
        std::fs::copy(source, target)?;
    }

    std::fs::write(
        staging.path().join("plugin.json"),
        serde_json::to_vec_pretty(manifest)?,
    )?;
    std::fs::rename(staging.path(), output).context("publish completed plugin directory")?;

    Ok(())
}

fn build_server_component(project: &Project, public: &Path) -> Result<()> {
    println!("Building server component for {}...", project.name);

    let status = Command::new("cargo")
        .current_dir(&project.directory)
        .args([
            "build",
            "--lib",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
            "--no-default-features",
            "--features",
            "server",
            "--package",
        ])
        .arg(&project.name)
        .arg("--target-dir")
        .arg(&project.target_directory)
        .status()
        .context("build server library; install the wasm32-unknown-unknown Rust target")?;

    ensure!(
        status.success(),
        "server build failed ({status}); no plugin directory was written"
    );

    let source = project
        .target_directory
        .join("wasm32-unknown-unknown/release")
        .join(format!("{}.wasm", project.server.replace('-', "_")));

    let status = Command::new("wasm-tools")
        .args(["component", "new"])
        .arg(&source)
        .arg("-o")
        .arg(public.join(PluginFilePath::server_module()))
        .status()
        .context(
            "create server component; install wasm-tools with `cargo install wasm-tools --locked`",
        )?;

    ensure!(
        status.success(),
        "server component creation failed ({status})"
    );

    Ok(())
}

fn resolve_project(args: &BuildArgs) -> Result<Project> {
    let mut command = MetadataCommand::new();
    command.no_deps();
    let manifest = match &args.manifest_path {
        Some(path) => path.clone(),
        None => {
            let output = Command::new("cargo")
                .args(["locate-project", "--message-format", "plain"])
                .output()
                .context("locate current Cargo project")?;
            ensure!(
                output.status.success(),
                "cannot locate Cargo project: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
            PathBuf::from(
                String::from_utf8(output.stdout)
                    .context("Cargo manifest path is not UTF-8")?
                    .trim(),
            )
        }
    };

    let manifest = manifest
        .canonicalize()
        .with_context(|| format!("resolve manifest {}", manifest.display()))?;
    command.manifest_path(&manifest);
    let metadata = command.exec().context("read Cargo metadata")?;
    let package = select_package(&metadata, args.package.as_deref(), Some(&manifest))?;
    let target = select_bin(package, args.bin.as_deref())?;
    ensure!(
        package.features.contains_key("web") && package.features.contains_key("server"),
        "plugins must define web and server features"
    );

    ensure!(
        Path::new(&target.name).components().count() == 1 && !target.name.contains(['/', '\\']),
        "unsupported binary name"
    );

    let server = package
        .targets
        .iter()
        .find(|target| target.kind.contains(&TargetKind::CDyLib))
        .context("plugins must define a cdylib library target for server code")?;

    Ok(Project {
        name: package.name.clone(),
        version: package.version.to_string(),
        server: server.name.clone(),
        bin: target.name.clone(),
        directory: package
            .manifest_path
            .parent()
            .context("manifest has no parent")?
            .as_std_path()
            .to_path_buf(),
        target_directory: metadata.target_directory.as_std_path().to_path_buf(),
    })
}

fn select_package<'a>(
    metadata: &'a Metadata,
    name: Option<&str>,
    manifest: Option<&Path>,
) -> Result<&'a Package> {
    let members: Vec<_> = metadata
        .packages
        .iter()
        .filter(|package| metadata.workspace_members.contains(&package.id))
        .collect();
    if let Some(name) = name {
        return members
            .into_iter()
            .find(|package| package.name == name)
            .with_context(|| format!("workspace has no package '{name}'"));
    }
    if let Some(manifest) = manifest {
        if let Some(package) = members.iter().find(|package| {
            package
                .manifest_path
                .as_std_path()
                .canonicalize()
                .ok()
                .as_deref()
                == Some(manifest)
        }) {
            return Ok(package);
        }
    } else if let Some(package) = metadata.root_package() {
        return Ok(package);
    }
    match members.as_slice() {
        [package] => Ok(package),
        _ => bail!(
            "package selection is ambiguous; use --package ({})",
            members
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn select_bin<'a>(package: &'a Package, name: Option<&str>) -> Result<&'a Target> {
    let bins: Vec<_> = package
        .targets
        .iter()
        .filter(|target| target.kind.contains(&TargetKind::Bin))
        .collect();
    if let Some(name) = name {
        return bins
            .into_iter()
            .find(|target| target.name == name)
            .with_context(|| format!("package '{}' has no binary '{name}'", package.name));
    }
    match bins.as_slice() {
        [target] => Ok(target),
        [] => bail!("package '{}' has no binary target", package.name),
        _ => bail!(
            "binary selection is ambiguous; use --bin ({})",
            bins.iter()
                .map(|b| b.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn check_dx(dx: &Path) -> Result<()> {
    let output = Command::new(dx).arg("--version").output().context(
        "find dx; install Dioxus CLI with `cargo install dioxus-cli --version 0.7.10 --locked`",
    )?;

    ensure!(output.status.success(), "dx --version failed");
    let version = String::from_utf8_lossy(&output.stdout);
    ensure!(
        version
            .split_whitespace()
            .nth(1)
            .is_some_and(|version| version.starts_with("0.7.")),
        "unsupported Dioxus CLI version '{}'; canopy requires 0.7.x",
        version.trim()
    );

    Ok(())
}

fn clean_public(target: &Path, public: &Path) -> Result<()> {
    // Never follow a symlink into user-owned source when cleaning build output.
    let relative = public
        .strip_prefix(target)
        .context("build output is outside Cargo target directory")?;
    let mut current = target.to_path_buf();
    for part in relative.components() {
        ensure!(
            matches!(part, Component::Normal(_)),
            "invalid build output path"
        );
        current.push(part);
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) => ensure!(
                metadata.is_dir() && !metadata.file_type().is_symlink(),
                "build output path is not a regular directory: {}",
                current.display()
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error).context("inspect build output"),
        }
    }
    if public.exists() {
        std::fs::remove_dir_all(public).context("clean previous Dioxus public output")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> (tempfile::TempDir, Metadata) {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(
            temp.path().join("Cargo.toml"),
            r#"
[workspace]
members = ["single", "multiple"]
resolver = "3"
[workspace.package]
version = "1.2.3"
description = "Inherited plugin description"
"#,
        )
        .unwrap();

        for name in ["single", "multiple"] {
            let directory = temp.path().join(name);
            std::fs::create_dir_all(directory.join("src")).unwrap();
            std::fs::write(
                directory.join("Cargo.toml"),
                format!(
                    r#"
[package]
name = "{name}"
version.workspace = true
description.workspace = true
edition = "2024"
[lib]
crate-type = ["cdylib"]
[features]
web = []
server = []
"#
                ),
            )
            .unwrap();
            std::fs::write(directory.join("src/main.rs"), "fn main() {}\n").unwrap();
            std::fs::write(directory.join("src/lib.rs"), "pub fn server() {}\n").unwrap();
        }
        std::fs::create_dir_all(temp.path().join("multiple/src/bin")).unwrap();
        std::fs::write(
            temp.path().join("multiple/src/bin/other.rs"),
            "fn main() {}\n",
        )
        .unwrap();

        let metadata = MetadataCommand::new()
            .manifest_path(temp.path().join("Cargo.toml"))
            .no_deps()
            .other_options(vec!["--offline".into()])
            .exec()
            .unwrap();
        (temp, metadata)
    }

    #[test]
    fn select_workspace_packages_and_binary_targets() {
        let (temp, metadata) = workspace();
        assert!(select_package(&metadata, None, None).is_err());
        assert!(select_package(&metadata, Some("missing"), None).is_err());
        let single_manifest = temp
            .path()
            .join("single/Cargo.toml")
            .canonicalize()
            .unwrap();

        let single = select_package(&metadata, None, Some(&single_manifest)).unwrap();

        assert_eq!(single.name, "single");
        assert_eq!(select_bin(single, None).unwrap().name, "single");
        assert!(select_bin(single, Some("missing")).is_err());
        let multiple = select_package(&metadata, Some("multiple"), None).unwrap();

        assert!(select_bin(multiple, None).is_err());
        assert_eq!(select_bin(multiple, Some("other")).unwrap().name, "other");
        let project = resolve_project(&BuildArgs {
            name: "test/single".into(),
            manifest_path: Some(single_manifest),
            ..Default::default()
        })
        .unwrap();

        assert_eq!(project.version, "1.2.3");
        assert_eq!(project.server.as_str(), "single");
        assert_eq!(
            project.target_directory,
            crate::paths::normalize(metadata.target_directory.as_std_path()).unwrap()
        );
    }

    #[cfg(unix)]
    fn fake_dx(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, format!("#!/bin/sh\nset -eu\nif [ \"$1\" = --version ]; then echo 'dioxus 0.7.10'; exit 0; fi\n{body}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    fn shell_quote(path: &Path) -> String {
        format!("'{}'", path.to_str().unwrap().replace('\'', "'\\''"))
    }

    #[cfg(unix)]
    #[test]
    fn failed_compiler_does_not_publish_directory() {
        let (temp, _) = workspace();
        let dx = temp.path().join("dx");
        fake_dx(&dx, "exit 42");
        let output = temp.path().join("failed.plugin");
        let args = BuildArgs {
            name: "test/single".into(),
            manifest_path: Some(temp.path().join("single/Cargo.toml")),
            output: Some(output.clone()),
            ..Default::default()
        };

        assert!(
            build_with_dx(&args, &dx)
                .unwrap_err()
                .to_string()
                .contains("dx build failed")
        );

        assert!(!output.exists());
    }

    #[cfg(unix)]
    #[test]
    fn build_pipeline_cleans_stale_output_and_packages_current_artifacts() {
        let (temp, metadata) = workspace();
        let platform = metadata
            .target_directory
            .as_std_path()
            .join("dx/single/release/web");
        let public = platform.join("public");
        std::fs::create_dir_all(&public).unwrap();
        std::fs::write(public.join("stale.js"), "old").unwrap();

        let fixture = temp.path().join("fixture");
        std::fs::create_dir_all(fixture.join("assets")).unwrap();

        for name in ["app-current.js", "app_bg-current.wasm"] {
            std::fs::write(fixture.join("assets").join(name), "current").unwrap();
        }
        std::fs::write(
            fixture.join("index.html"),
            "<html><body>Plugin</body></html>",
        )
        .unwrap();

        let manifest = serde_json::json!({
            "cli_version": "0.7.10",
            "assets": {
                public.join("wasm/single.js").to_str().unwrap(): [{"bundled_path": "app-current.js"}],
                public.join("wasm/single_bg.wasm").to_str().unwrap(): [{"bundled_path": "app_bg-current.wasm"}]
            }
        });
        let manifest_source = temp.path().join("build-manifest.json");
        std::fs::write(&manifest_source, serde_json::to_vec(&manifest).unwrap()).unwrap();

        let arguments = temp.path().join("arguments.txt");
        let dx = temp.path().join("dx");
        fake_dx(
            &dx,
            &format!(
                "printf '%s\\n' \"$@\" > {}\ncp -R {} {}\ncp {} {}",
                shell_quote(&arguments),
                shell_quote(&fixture),
                shell_quote(&public),
                shell_quote(&manifest_source),
                shell_quote(&platform.join(".manifest.json"))
            ),
        );

        let args = BuildArgs {
            name: "test/single".into(),
            manifest_path: Some(temp.path().join("single/Cargo.toml")),
            ..Default::default()
        };

        let output = build_with_dx(&args, &dx).unwrap();

        assert_eq!(
            output,
            crate::paths::normalize(
                &metadata
                    .target_directory
                    .as_std_path()
                    .join("single-1.2.3.plugin")
            )
            .unwrap()
        );

        assert!(!output.join("files/stale.js").exists());
        assert!(output.join("files/index.html").is_file());
        assert!(output.join("files/assets/app-current.js").is_file());
        assert!(output.join("files/server.wasm").is_file());

        let manifest: BuildManifest =
            serde_json::from_slice(&std::fs::read(output.join("plugin.json")).unwrap()).unwrap();

        assert_eq!(manifest.name, "test/single");
        assert_eq!(manifest.version, "1.2.3");

        assert_eq!(
            std::fs::read_to_string(arguments).unwrap(),
            "build\n--web\n--release\n--fullstack\nfalse\n--no-default-features\n--features\nweb\n--package\nsingle\n--bin\nsingle\n--base-path\n/plugins/test/single/1.2.3/files\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn cleaning_refuses_symlinked_build_output() {
        let temp = tempfile::tempdir().unwrap();

        let target = temp.path().join("target");
        let outside = temp.path().join("source");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep"), "source").unwrap();
        std::os::unix::fs::symlink(&outside, target.join("dx")).unwrap();

        assert!(clean_public(&target, &target.join("dx/app/release/web/public")).is_err());
        assert!(outside.join("keep").exists());
    }
}
