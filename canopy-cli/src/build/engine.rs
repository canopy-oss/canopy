use std::{
    path::{Path, PathBuf},
    process::Command,
};

use canopy_plugin_registry::PluginVersion;
use cargo_metadata::{Metadata, MetadataCommand, Package, Target, TargetKind};

use crate::build::{
    BinaryName, BuildEngine, BuildEngineError, PluginProject, ProjectRequest,
    dioxus_manifest::SUPPORTED_DIOXUS_VERSION_PREFIX,
};

/// Subprocess-backed [`BuildEngine`] using Cargo, Dioxus CLI, and `wasm-tools`.
#[derive(Debug, Clone)]
pub struct DioxusCargoBuildEngine {
    dx_program: PathBuf,
}

impl DioxusCargoBuildEngine {
    pub fn new() -> Self {
        Self {
            dx_program: PathBuf::from("dx"),
        }
    }

    pub fn with_dx_program(dx_program: impl Into<PathBuf>) -> Self {
        Self {
            dx_program: dx_program.into(),
        }
    }
}

impl Default for DioxusCargoBuildEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl BuildEngine for DioxusCargoBuildEngine {
    fn resolve_project(&self, request: &ProjectRequest) -> Result<PluginProject, BuildEngineError> {
        let mut command = MetadataCommand::new();
        command.no_deps();

        let manifest = match &request.manifest_path {
            Some(path) => path.clone(),
            None => locate_cargo_manifest()?,
        };

        let manifest = manifest.canonicalize().map_err(|error| {
            BuildEngineError::ProjectResolution(anyhow::anyhow!(
                "resolve manifest {}: {error}",
                manifest.display()
            ))
        })?;

        command.manifest_path(&manifest);

        let metadata = command.exec().map_err(|error| {
            BuildEngineError::ProjectResolution(anyhow::anyhow!("read Cargo metadata: {error}"))
        })?;

        let package = select_package(&metadata, request.package.as_deref(), Some(&manifest))?;
        let target = select_bin(package, request.bin.as_deref())?;

        if !package.features.contains_key("web") || !package.features.contains_key("server") {
            return Err(BuildEngineError::ProjectResolution(anyhow::anyhow!(
                "plugins must define web and server features"
            )));
        }

        let bin = BinaryName::new(&target.name)
            .map_err(|error| BuildEngineError::ProjectResolution(error.into()))?;

        let version = PluginVersion::new(package.version.to_string())
            .map_err(|error| BuildEngineError::ProjectResolution(error.into()))?;

        let server = package
            .targets
            .iter()
            .find(|target| target.kind.contains(&TargetKind::CDyLib))
            .ok_or_else(|| {
                BuildEngineError::ProjectResolution(anyhow::anyhow!(
                    "plugins must define a cdylib library target for server code"
                ))
            })?;

        let directory = package
            .manifest_path
            .parent()
            .ok_or_else(|| {
                BuildEngineError::ProjectResolution(anyhow::anyhow!("manifest has no parent"))
            })?
            .as_std_path()
            .to_path_buf();

        Ok(PluginProject {
            name: package.name.clone(),
            version,
            server: server.name.clone(),
            bin,
            directory,
            target_directory: metadata.target_directory.as_std_path().to_path_buf(),
        })
    }

    fn check_toolchain(&self) -> Result<(), BuildEngineError> {
        let output = Command::new(&self.dx_program)
            .arg("--version")
            .output()
            .map_err(|error| {
                BuildEngineError::Toolchain(anyhow::anyhow!(
                    "find dx; install Dioxus CLI with `cargo install dioxus-cli --version 0.7.10 --locked`: {error}"
                ))
            })?;

        if !output.status.success() {
            return Err(BuildEngineError::Toolchain(anyhow::anyhow!(
                "dx --version failed"
            )));
        }

        let version = String::from_utf8_lossy(&output.stdout);

        let supported = version
            .split_whitespace()
            .nth(1)
            .is_some_and(|version| version.starts_with(SUPPORTED_DIOXUS_VERSION_PREFIX));

        if !supported {
            return Err(BuildEngineError::UnsupportedDioxusVersion(
                version.trim().to_owned(),
            ));
        }

        Ok(())
    }

    fn build_web(&self, project: &PluginProject, base_path: &str) -> Result<(), BuildEngineError> {
        let status = Command::new(&self.dx_program)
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
            .arg(project.bin.as_str())
            .arg("--base-path")
            .arg(base_path)
            .status()
            .map_err(|error| {
                BuildEngineError::WebBuildFailed(anyhow::anyhow!(
                    "run dx build; install dioxus-cli 0.7.x and the wasm32-unknown-unknown Rust target: {error}"
                ))
            })?;

        if !status.success() {
            return Err(BuildEngineError::WebBuildFailed(anyhow::anyhow!(
                "dx build failed ({status}); no plugin directory was written"
            )));
        }

        Ok(())
    }

    fn build_server_component(
        &self,
        project: &PluginProject,
        output_path: &Path,
    ) -> Result<(), BuildEngineError> {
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
            .map_err(|error| {
                BuildEngineError::ServerBuildFailed(anyhow::anyhow!(
                    "build server library; install the wasm32-unknown-unknown Rust target: {error}"
                ))
            })?;

        if !status.success() {
            return Err(BuildEngineError::ServerBuildFailed(anyhow::anyhow!(
                "server build failed ({status}); no plugin directory was written"
            )));
        }

        let source = project
            .target_directory
            .join("wasm32-unknown-unknown/release")
            .join(format!("{}.wasm", project.server.replace('-', "_")));

        let status = Command::new("wasm-tools")
            .args(["component", "new"])
            .arg(&source)
            .arg("-o")
            .arg(output_path)
            .status()
            .map_err(|error| {
                BuildEngineError::ServerBuildFailed(anyhow::anyhow!(
                    "create server component; install wasm-tools with `cargo install wasm-tools --locked`: {error}"
                ))
            })?;

        if !status.success() {
            return Err(BuildEngineError::ServerBuildFailed(anyhow::anyhow!(
                "server component creation failed ({status})"
            )));
        }

        Ok(())
    }
}

fn locate_cargo_manifest() -> Result<PathBuf, BuildEngineError> {
    let output = Command::new("cargo")
        .args(["locate-project", "--message-format", "plain"])
        .output()
        .map_err(|error| {
            BuildEngineError::ProjectResolution(anyhow::anyhow!(
                "locate current Cargo project: {error}"
            ))
        })?;

    if !output.status.success() {
        return Err(BuildEngineError::ProjectResolution(anyhow::anyhow!(
            "cannot locate Cargo project: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }

    let manifest = String::from_utf8(output.stdout).map_err(|error| {
        BuildEngineError::ProjectResolution(anyhow::anyhow!(
            "Cargo manifest path is not UTF-8: {error}"
        ))
    })?;

    Ok(PathBuf::from(manifest.trim()))
}

fn select_package<'a>(
    metadata: &'a Metadata,
    name: Option<&str>,
    manifest: Option<&Path>,
) -> Result<&'a Package, BuildEngineError> {
    let members: Vec<_> = metadata
        .packages
        .iter()
        .filter(|package| metadata.workspace_members.contains(&package.id))
        .collect();

    if let Some(name) = name {
        return members
            .into_iter()
            .find(|package| package.name == name)
            .ok_or_else(|| {
                BuildEngineError::ProjectResolution(anyhow::anyhow!(
                    "workspace has no package '{name}'"
                ))
            });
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
        _ => {
            let names = members
                .iter()
                .map(|package| package.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");

            Err(BuildEngineError::ProjectResolution(anyhow::anyhow!(
                "package selection is ambiguous; use --package ({names})"
            )))
        }
    }
}

fn select_bin<'a>(
    package: &'a Package,
    name: Option<&str>,
) -> Result<&'a Target, BuildEngineError> {
    let bins: Vec<_> = package
        .targets
        .iter()
        .filter(|target| target.kind.contains(&TargetKind::Bin))
        .collect();

    if let Some(name) = name {
        return bins
            .into_iter()
            .find(|target| target.name == name)
            .ok_or_else(|| {
                BuildEngineError::ProjectResolution(anyhow::anyhow!(
                    "package '{}' has no binary '{name}'",
                    package.name
                ))
            });
    }

    match bins.as_slice() {
        [target] => Ok(target),
        [] => Err(BuildEngineError::ProjectResolution(anyhow::anyhow!(
            "package '{}' has no binary target",
            package.name
        ))),
        _ => {
            let names = bins
                .iter()
                .map(|target| target.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");

            Err(BuildEngineError::ProjectResolution(anyhow::anyhow!(
                "binary selection is ambiguous; use --bin ({names})"
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::NormalizedPath;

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

        let engine = DioxusCargoBuildEngine::new();

        let project = engine
            .resolve_project(&ProjectRequest {
                manifest_path: Some(single_manifest),
                ..Default::default()
            })
            .unwrap();

        assert_eq!(project.version.as_str(), "1.2.3");
        assert_eq!(project.server, "single");

        let expected_target =
            NormalizedPath::try_from(metadata.target_directory.as_std_path()).unwrap();

        assert_eq!(project.target_directory, expected_target.as_path());
    }
}
