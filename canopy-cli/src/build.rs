use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

use canopy_protocol::{PluginFilePath, PluginName, PluginVersion};
use serde::Deserialize;

pub mod normalized_path;

pub use normalized_path::{NormalizedPath, NormalizedPathError};

/// Host-provided NSH virtual module names that plugins must not declare in `package.json`.
const HOST_PROVIDED_NSH_PACKAGES: &[&str] = &["nsh", "nsh-longbridge"];

/// Canopy plugin metadata embedded in `package.json`.
#[derive(Debug, Clone, Deserialize)]
pub struct PluginPackageManifest {
    pub name: PluginName,
    pub version: PluginVersion,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub canopy: CanopyManifestConfig,
    #[serde(default)]
    pub dependencies: HashMap<String, serde_json::Value>,
    #[serde(default, rename = "devDependencies")]
    pub dev_dependencies: HashMap<String, serde_json::Value>,
    #[serde(default, rename = "peerDependencies")]
    pub peer_dependencies: HashMap<String, serde_json::Value>,
    #[serde(default, rename = "optionalDependencies")]
    pub optional_dependencies: HashMap<String, serde_json::Value>,
}

/// Optional `"canopy"` configuration section inside `package.json`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CanopyManifestConfig {
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default = "default_frontend_path")]
    pub frontend: PathBuf,
    #[serde(default)]
    pub server: Option<PathBuf>,
}

impl Default for CanopyManifestConfig {
    fn default() -> Self {
        Self {
            display_name: None,
            frontend: default_frontend_path(),
            server: None,
        }
    }
}

fn default_frontend_path() -> PathBuf {
    PathBuf::from("src/frontend.tsx")
}

/// Input parameters for [`PluginBuildService::build`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildRequest {
    pub manifest_path: Option<PathBuf>,
    pub output: Option<PathBuf>,
}

/// Completed plugin build result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildOutput {
    pub path: NormalizedPath,
    pub name: PluginName,
    pub version: PluginVersion,
}

/// In-memory compiled plugin bundle produced for local hot-reload development.
#[derive(Debug, Clone)]
pub struct InMemoryPluginBundle {
    pub name: PluginName,
    pub version: PluginVersion,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub frontend_code: String,
    pub server_code: Option<String>,
    pub assets: HashMap<String, Vec<u8>>,
}

/// Reads and parses a plugin's `package.json` manifest.
pub(crate) fn read_package_manifest(
    manifest_path: &Path,
) -> Result<PluginPackageManifest, PluginBuildError> {
    let raw_manifest = fs::read_to_string(manifest_path).map_err(|error| {
        PluginBuildError::Manifest(anyhow::anyhow!(
            "could not read {}: {error}",
            manifest_path.display()
        ))
    })?;

    let manifest: PluginPackageManifest = serde_json::from_str(&raw_manifest).map_err(|error| {
        PluginBuildError::Manifest(anyhow::anyhow!(
            "invalid {}: {error}",
            manifest_path.display()
        ))
    })?;

    validate_host_provided_dependencies(&manifest, manifest_path)?;

    Ok(manifest)
}

/// Rejects `nsh` and `nsh-longbridge` entries in `package.json` dependency sections.
fn validate_host_provided_dependencies(
    manifest: &PluginPackageManifest,
    manifest_path: &Path,
) -> Result<(), PluginBuildError> {
    let sections = [
        ("dependencies", &manifest.dependencies),
        ("devDependencies", &manifest.dev_dependencies),
        ("peerDependencies", &manifest.peer_dependencies),
        ("optionalDependencies", &manifest.optional_dependencies),
    ];

    let mut disallowed = Vec::new();

    for (section, deps) in sections {
        for pkg in HOST_PROVIDED_NSH_PACKAGES {
            if deps.contains_key(*pkg) {
                disallowed.push(format!("'{pkg}' in {section}"));
            }
        }
    }

    if !disallowed.is_empty() {
        return Err(PluginBuildError::Manifest(anyhow::anyhow!(
            "{} must not declare host-provided NSH packages ({}). Canopy provides 'nsh', 'nsh/base', and 'nsh-longbridge' at runtime and ships their TypeScript declarations inside '@canopy-oss/plugin-sdk'. Remove them from package.json and extend '@canopy-oss/plugin-sdk/tsconfig.json'.",
            manifest_path.display(),
            disallowed.join(", "),
        )));
    }

    Ok(())
}

/// Compiles a plugin project's frontend TSX, optional QuickJS server module, and static assets into memory.
pub(crate) async fn bundle_project_in_memory(
    manifest_path: &Path,
    sdk_override: Option<&Path>,
) -> Result<InMemoryPluginBundle, PluginBuildError> {
    let project = read_package_manifest(manifest_path)?;

    let project_dir = manifest_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    let frontend_path = project_dir.join(&project.canopy.frontend);

    let frontend_bundle = nsh_bundler::bundle_async(&nsh_bundler::BundleOptions {
        entry: frontend_path,
        ui_sets: vec![
            nsh_base::registry().into(),
            nsh_longbridge::registry().into(),
        ],
        asset_root_from: Some(manifest_path.to_path_buf()),
        ..Default::default()
    })
    .await
    .map_err(|error| PluginBuildError::FrontendCompile(anyhow::anyhow!("{}", error.plain)))?;

    let server_path = project
        .canopy
        .server
        .as_ref()
        .map(|path| project_dir.join(path))
        .or_else(|| {
            let default_path = project_dir.join("src/service.ts");

            default_path.is_file().then_some(default_path)
        });

    let server_code = match server_path {
        Some(path) => Some(bundle_server_module_with_sdk(&project_dir, &path, sdk_override).await?),
        None => None,
    };

    let assets = collect_bundled_assets(&frontend_bundle.asset_root, &frontend_bundle.assets)?;

    Ok(InMemoryPluginBundle {
        name: project.name,
        version: project.version,
        display_name: project.canopy.display_name,
        description: project.description,
        frontend_code: frontend_bundle.code,
        server_code,
        assets,
    })
}

/// Errors returned by [`PluginBuildService`].
#[derive(Debug, thiserror::Error)]
pub enum PluginBuildError {
    #[error("failed to read plugin manifest: {0}")]
    Manifest(#[source] anyhow::Error),
    #[error("failed to compile frontend TSX: {0}")]
    FrontendCompile(#[source] anyhow::Error),
    #[error("failed to compile server TypeScript: {0}")]
    ServerCompile(#[source] anyhow::Error),
    #[error("build I/O error: {0}")]
    Io(#[source] anyhow::Error),
    #[error(transparent)]
    Path(#[from] NormalizedPathError),
}

/// Compiles NSH frontend TSX and optional QuickJS server TypeScript into `dist/files/`.
#[derive(Default)]
pub struct PluginBuildService;

impl PluginBuildService {
    pub fn new() -> Self {
        Self
    }

    pub async fn build(&self, request: &BuildRequest) -> Result<BuildOutput, PluginBuildError> {
        let cwd = std::env::current_dir().map_err(|err| PluginBuildError::Io(err.into()))?;

        let manifest_path = request
            .manifest_path
            .as_ref()
            .map(|path| {
                if path.is_dir() {
                    path.join("package.json")
                } else {
                    path.clone()
                }
            })
            .unwrap_or_else(|| cwd.join("package.json"));

        let manifest_path = if manifest_path.is_absolute() {
            manifest_path
        } else {
            cwd.join(manifest_path)
        };

        let project = read_package_manifest(&manifest_path)?;

        let project_dir = manifest_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();

        let raw_output = request.output.as_ref().map_or_else(
            || project_dir.join("dist"),
            |path| {
                if path.is_absolute() {
                    path.clone()
                } else {
                    cwd.join(path)
                }
            },
        );

        let output = NormalizedPath::try_from(raw_output)?;
        let frontend_path = project_dir.join(&project.canopy.frontend);

        let frontend_bundle = nsh_bundler::bundle_async(&nsh_bundler::BundleOptions {
            entry: frontend_path,
            ui_sets: vec![
                nsh_base::registry().into(),
                nsh_longbridge::registry().into(),
            ],
            asset_root_from: Some(manifest_path.clone()),
            ..Default::default()
        })
        .await
        .map_err(|error| PluginBuildError::FrontendCompile(anyhow::anyhow!("{}", error.plain)))?;

        let server_path = project
            .canopy
            .server
            .as_ref()
            .map(|path| project_dir.join(path))
            .or_else(|| {
                let default_path = project_dir.join("src/service.ts");

                default_path.is_file().then_some(default_path)
            });

        let server_code = match server_path {
            Some(path) => Some(bundle_server_module(&project_dir, &path).await?),
            None => None,
        };

        let files_dir = output.as_path().join("files");

        if files_dir.exists() {
            fs::remove_dir_all(&files_dir).map_err(|err| PluginBuildError::Io(err.into()))?;
        }

        fs::create_dir_all(&files_dir).map_err(|err| PluginBuildError::Io(err.into()))?;

        fs::write(
            files_dir.join(PluginFilePath::frontend_script().as_path()),
            frontend_bundle.code,
        )
        .map_err(|err| PluginBuildError::Io(err.into()))?;

        if let Some(code) = server_code {
            fs::write(
                files_dir.join(PluginFilePath::server_module().as_path()),
                code,
            )
            .map_err(|err| PluginBuildError::Io(err.into()))?;
        }

        copy_bundled_assets(
            &frontend_bundle.asset_root,
            &frontend_bundle.assets,
            &files_dir,
        )?;

        Ok(BuildOutput {
            path: output,
            name: project.name,
            version: project.version,
        })
    }
}

/// Collects static assets imported by the NSH frontend bundle into an in-memory map.
fn collect_bundled_assets(
    asset_root: &Path,
    assets: &[PathBuf],
) -> Result<HashMap<String, Vec<u8>>, PluginBuildError> {
    let reserved_frontend = PluginFilePath::frontend_script();
    let reserved_server = PluginFilePath::server_module();
    let mut collected = HashMap::with_capacity(assets.len());

    for rel in assets {
        let normalized = rel.to_string_lossy().replace('\\', "/");

        let file_path = PluginFilePath::new(&normalized).map_err(|error| {
            PluginBuildError::FrontendCompile(anyhow::anyhow!(
                "invalid bundled asset path '{normalized}': {error}"
            ))
        })?;

        if file_path == reserved_frontend || file_path == reserved_server {
            return Err(PluginBuildError::FrontendCompile(anyhow::anyhow!(
                "bundled asset path '{normalized}' conflicts with reserved plugin entrypoint"
            )));
        }

        let source = asset_root.join(rel);

        let bytes = fs::read(&source).map_err(|error| {
            PluginBuildError::Io(anyhow::anyhow!(
                "failed to read bundled asset {}: {error}",
                source.display()
            ))
        })?;

        collected.insert(normalized, bytes);
    }

    Ok(collected)
}

/// Copies static assets imported by the NSH frontend bundle into the plugin's `files/` directory.
fn copy_bundled_assets(
    asset_root: &Path,
    assets: &[PathBuf],
    files_dir: &Path,
) -> Result<(), PluginBuildError> {
    let reserved_frontend = PluginFilePath::frontend_script();
    let reserved_server = PluginFilePath::server_module();

    for rel in assets {
        let normalized = rel.to_string_lossy().replace('\\', "/");

        let file_path = PluginFilePath::new(&normalized).map_err(|error| {
            PluginBuildError::FrontendCompile(anyhow::anyhow!(
                "invalid bundled asset path '{normalized}': {error}"
            ))
        })?;

        if file_path == reserved_frontend || file_path == reserved_server {
            return Err(PluginBuildError::FrontendCompile(anyhow::anyhow!(
                "bundled asset path '{normalized}' conflicts with reserved plugin entrypoint"
            )));
        }

        let source = asset_root.join(rel);

        let bytes = fs::read(&source).map_err(|error| {
            PluginBuildError::Io(anyhow::anyhow!(
                "failed to read bundled asset {}: {error}",
                source.display()
            ))
        })?;

        let dest = files_dir.join(file_path.as_path());

        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|err| PluginBuildError::Io(err.into()))?;
        }

        fs::write(&dest, bytes).map_err(|err| PluginBuildError::Io(err.into()))?;
    }

    Ok(())
}

type ResolveAlias = (String, Vec<Option<String>>);

/// Reads `"resolve": { "alias": { ... } }` from `project_dir/nsh.json` when present.
fn read_project_aliases(project_dir: &Path) -> Result<Vec<ResolveAlias>, PluginBuildError> {
    let config_path = project_dir.join("nsh.json");

    if !config_path.is_file() {
        return Ok(Vec::new());
    }

    let raw = fs::read_to_string(&config_path).map_err(|err| PluginBuildError::Io(err.into()))?;

    let value: serde_json::Value = serde_json::from_str(&raw).map_err(|err| {
        PluginBuildError::ServerCompile(anyhow::anyhow!("invalid nsh.json: {err}"))
    })?;

    let Some(alias_map) = value
        .get("resolve")
        .and_then(|resolve| resolve.get("alias"))
        .and_then(|alias| alias.as_object())
    else {
        return Ok(Vec::new());
    };

    let mut aliases = Vec::with_capacity(alias_map.len());

    for (from, to) in alias_map {
        let Some(target) = to.as_str() else {
            continue;
        };

        let resolved = if target.starts_with('.') {
            project_dir.join(target).to_string_lossy().into_owned()
        } else {
            target.to_owned()
        };

        aliases.push((from.clone(), vec![Some(resolved)]));
    }

    Ok(aliases)
}

/// Bundles a TypeScript/JavaScript QuickJS server plugin module with decorator metadata enabled.
async fn bundle_server_module(
    project_dir: &Path,
    entry: &Path,
) -> Result<String, PluginBuildError> {
    bundle_server_module_with_sdk(project_dir, entry, None).await
}

async fn bundle_server_module_with_sdk(
    project_dir: &Path,
    entry: &Path,
    sdk_override: Option<&Path>,
) -> Result<String, PluginBuildError> {
    let mut aliases = read_project_aliases(project_dir)?;

    if let Some(sdk_dir) = sdk_override {
        for (alias_key, rel_path) in [
            ("@canopy-oss/plugin-sdk/server", "ts/server.ts"),
            ("@canopy-oss/plugin-sdk/live", "ts/live.ts"),
        ] {
            let has_alias = aliases.iter().any(|(key, _)| key == alias_key);

            if !has_alias {
                let entry_path = sdk_dir.join(rel_path);

                if entry_path.is_file() {
                    aliases.push((
                        alias_key.to_owned(),
                        vec![Some(entry_path.to_string_lossy().into_owned())],
                    ));
                }
            }
        }
    }

    let mut resolve = rolldown_common::ResolveOptions {
        main_fields: Some(vec!["module".to_owned(), "main".to_owned()]),
        ..Default::default()
    };

    if !aliases.is_empty() {
        resolve.alias = Some(aliases);
    }

    let options = rolldown::BundlerOptions {
        input: Some(vec![rolldown::InputItem {
            import: entry.to_string_lossy().into_owned(),
            ..Default::default()
        }]),
        cwd: Some(project_dir.to_path_buf()),
        format: Some(rolldown::OutputFormat::Esm),
        platform: Some(rolldown::Platform::Neutral),
        minify: Some(rolldown::RawMinifyOptions::Bool(false)),
        code_splitting: Some(rolldown_common::CodeSplittingMode::Bool(false)),
        tsconfig: Some(rolldown_common::TsConfig::Auto(false)),
        resolve: Some(resolve),
        transform: Some(rolldown_common::BundlerTransformOptions {
            decorator: Some(rolldown_common::DecoratorOptions {
                legacy: Some(true),
                emit_decorator_metadata: Some(true),
                strict_null_checks: Some(false),
            }),
            ..Default::default()
        }),
        ..Default::default()
    };

    let mut bundler = rolldown::Bundler::new(options).map_err(|errors| {
        let message = errors
            .into_vec()
            .into_iter()
            .map(|diag| diag.to_diagnostic().convert_to_string(false))
            .collect::<Vec<_>>()
            .join("\n");

        PluginBuildError::ServerCompile(anyhow::anyhow!(message))
    })?;

    let output = bundler.generate().await.map_err(|errors| {
        let message = errors
            .into_vec()
            .into_iter()
            .map(|diag| diag.to_diagnostic().convert_to_string(false))
            .collect::<Vec<_>>()
            .join("\n");

        PluginBuildError::ServerCompile(anyhow::anyhow!(message))
    })?;

    for asset in output.assets {
        if let rolldown_common::Output::Chunk(chunk) = asset
            && chunk.is_entry
        {
            return Ok(chunk.code.clone());
        }
    }

    Err(PluginBuildError::ServerCompile(anyhow::anyhow!(
        "rolldown produced no entry chunk for {}",
        entry.display()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn build_copies_imported_assets_into_plugin_files_directory() {
        let temp = tempfile::tempdir().unwrap();
        let project_dir = temp.path().join("demo");
        let src_dir = project_dir.join("src");
        let assets_dir = project_dir.join("assets");

        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&assets_dir).unwrap();

        fs::write(
            project_dir.join("package.json"),
            r#"{"name":"@acme/demo","version":"1.0.0"}"#,
        )
        .unwrap();

        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"></svg>"#;
        fs::write(assets_dir.join("logo.svg"), svg).unwrap();

        fs::write(
            src_dir.join("frontend.tsx"),
            r#"
import { Image, mount } from "nsh";
import logo from "../assets/logo.svg";

mount(() => <Image source={logo} />);
"#,
        )
        .unwrap();

        let output_dir = temp.path().join("dist");

        let built = PluginBuildService::new()
            .build(&BuildRequest {
                manifest_path: Some(project_dir.join("package.json")),
                output: Some(output_dir.clone()),
            })
            .await
            .unwrap();

        assert_eq!(
            built.path,
            NormalizedPath::try_from(output_dir.clone()).unwrap()
        );

        let copied_svg = fs::read_to_string(output_dir.join("files/assets/logo.svg")).unwrap();
        assert_eq!(copied_svg, svg);

        let bundle_js = fs::read_to_string(output_dir.join("files/frontend.js")).unwrap();
        assert!(bundle_js.contains("asset:/assets/logo.svg"));
    }

    #[tokio::test]
    async fn build_bundles_todo_server_with_decorator_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let output_dir = temp.path().join("todo-dist");

        PluginBuildService::new()
            .build(&BuildRequest {
                manifest_path: Some(repo_root.join("plugins/todo/package.json")),
                output: Some(output_dir.clone()),
            })
            .await
            .unwrap();

        let server_js = fs::read_to_string(output_dir.join("files/server.js")).unwrap();

        assert!(server_js.contains("design:paramtypes"), "{server_js}");
        assert!(!server_js.contains("nsh:rt"), "{server_js}");
    }

    #[tokio::test]
    async fn build_bundles_dto_field_decorator_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let project_dir = temp.path().join("dto-demo");
        let src_dir = project_dir.join("src");

        fs::create_dir_all(&src_dir).unwrap();

        fs::write(
            project_dir.join("package.json"),
            r#"{"name":"@acme/dto-demo","version":"1.0.0"}"#,
        )
        .unwrap();

        let sdk_server = repo_root
            .join("canopy-plugin/ts/server.ts")
            .display()
            .to_string();

        fs::write(
            project_dir.join("nsh.json"),
            format!(
                r#"{{ "resolve": {{ "alias": {{ "@canopy-oss/plugin-sdk/server": "{sdk_server}" }} }} }}"#
            ),
        )
        .unwrap();

        fs::write(
            src_dir.join("frontend.tsx"),
            "import { mount, View } from \"nsh\";\nmount(() => <View />);\n",
        )
        .unwrap();

        fs::write(
            src_dir.join("service.ts"),
            r#"
import { CanopyPlugin, field, rpc, service } from "@canopy-oss/plugin-sdk/server";

export class FilterInput {
  @field("Search query")
  query!: string;
}

@service("DTO demo")
export default class DemoService extends CanopyPlugin {
  @rpc("Search")
  async search(input: FilterInput): Promise<string> {
    return input.query;
  }
}
"#,
        )
        .unwrap();

        let output_dir = temp.path().join("dto-dist");

        PluginBuildService::new()
            .build(&BuildRequest {
                manifest_path: Some(project_dir.join("package.json")),
                output: Some(output_dir.clone()),
            })
            .await
            .unwrap();

        let server_js = fs::read_to_string(output_dir.join("files/server.js")).unwrap();

        assert!(server_js.contains("design:paramtypes"), "{server_js}");
        assert!(server_js.contains("design:type"), "{server_js}");
        assert!(!server_js.contains("nsh:rt"), "{server_js}");
    }

    #[test]
    fn manifest_rejects_host_provided_nsh_dependencies() {
        let temp = tempfile::tempdir().unwrap();
        let manifest_path = temp.path().join("package.json");

        fs::write(
            &manifest_path,
            r#"{
  "name": "@acme/bad-deps",
  "version": "1.0.0",
  "dependencies": {
    "@canopy-oss/plugin-sdk": "^0.1.0",
    "nsh": "^0.9.0"
  },
  "devDependencies": {
    "nsh-longbridge": "^0.1.0"
  }
}"#,
        )
        .unwrap();

        let err = read_package_manifest(&manifest_path).unwrap_err();
        let message = err.to_string();

        assert!(message.contains("'nsh' in dependencies"), "{message}");
        assert!(
            message.contains("'nsh-longbridge' in devDependencies"),
            "{message}"
        );
        assert!(message.contains("@canopy-oss/plugin-sdk"), "{message}");
    }

    #[test]
    fn manifest_allows_sdk_and_regular_dependencies() {
        let temp = tempfile::tempdir().unwrap();
        let manifest_path = temp.path().join("package.json");

        fs::write(
            &manifest_path,
            r#"{
  "name": "@acme/good-deps",
  "version": "1.0.0",
  "dependencies": {
    "@canopy-oss/plugin-sdk": "^0.1.0",
    "zod": "^3.23.0"
  }
}"#,
        )
        .unwrap();

        let manifest = read_package_manifest(&manifest_path).unwrap();

        assert_eq!(manifest.name.as_str(), "@acme/good-deps");
    }
}
