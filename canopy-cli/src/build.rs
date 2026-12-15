use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use canopy_plugin_registry::{PluginFilePath, PluginIdentity, PluginName, PluginVersion};

use crate::package::{
    BuildManifest, NormalizedPath, NormalizedPathError, PluginPackageError, PluginPackageStore,
};

pub mod binary_name;
pub mod dioxus_manifest;
pub mod engine;
pub mod progress;
#[cfg(test)]
mod tests;

pub use binary_name::{BinaryName, InvalidBinaryName};
pub use dioxus_manifest::{DioxusManifest, DioxusManifestError, Entrypoint};
pub use engine::DioxusCargoBuildEngine;
pub use progress::StdoutBuildProgress;

/// Parameters for locating a Cargo plugin package and binary target.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ProjectRequest {
    pub manifest_path: Option<PathBuf>,
    pub package: Option<String>,
    pub bin: Option<String>,
}

/// Resolved Cargo package metadata required to build a plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginProject {
    pub name: String,
    pub version: PluginVersion,
    pub server: String,
    pub bin: BinaryName,
    pub directory: PathBuf,
    pub target_directory: PathBuf,
}

impl PluginProject {
    /// Dioxus 0.7 release-web output directory under the Cargo target directory.
    pub fn web_platform_dir(&self) -> PathBuf {
        self.target_directory
            .join("dx")
            .join(self.bin.as_str())
            .join("release/web")
    }

    pub fn default_output_dir(&self) -> PathBuf {
        self.target_directory
            .join(format!("{}-{}.plugin", self.name, self.version))
    }
}

/// Input parameters for [`PluginBuildService::build`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildRequest {
    pub project: ProjectRequest,
    pub name: PluginName,
    pub output: Option<PathBuf>,
}

/// Completed plugin build result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildOutput {
    pub path: NormalizedPath,
    pub identity: PluginIdentity,
}

/// Errors returned by [`BuildEngine`] toolchain operations.
#[derive(Debug, thiserror::Error)]
pub enum BuildEngineError {
    #[error("project resolution failed: {0}")]
    ProjectResolution(#[source] anyhow::Error),
    #[error("unsupported Dioxus CLI version '{0}'; canopy requires 0.7.x")]
    UnsupportedDioxusVersion(String),
    #[error("dx build failed: {0}")]
    WebBuildFailed(#[source] anyhow::Error),
    #[error("server component build failed: {0}")]
    ServerBuildFailed(#[source] anyhow::Error),
    #[error("toolchain error: {0}")]
    Toolchain(#[source] anyhow::Error),
}

/// Outbound build toolchain for resolving Cargo projects and compiling plugin assets.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
pub trait BuildEngine: Send + Sync {
    fn resolve_project(&self, request: &ProjectRequest) -> Result<PluginProject, BuildEngineError>;

    fn check_toolchain(&self) -> Result<(), BuildEngineError>;

    fn build_web(&self, project: &PluginProject, base_path: &str) -> Result<(), BuildEngineError>;

    fn build_server_component(
        &self,
        project: &PluginProject,
        output_path: &Path,
    ) -> Result<(), BuildEngineError>;
}

/// Progress reporter for plugin build stages.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
pub trait BuildProgress: Send + Sync {
    fn building_web(&self, package: &str, version: &PluginVersion);

    fn building_server(&self, package: &str);
}

/// Errors returned by [`PluginBuildService`].
#[derive(Debug, thiserror::Error)]
pub enum PluginBuildError {
    #[error("output directory already exists: {0}")]
    OutputAlreadyExists(NormalizedPath),
    #[error("plugin output must be outside the Dioxus public directory")]
    OutputInsidePublicDirectory,
    #[error("browser build is missing index.html")]
    MissingIndexHtml,
    #[error("browser build is missing its entrypoints")]
    MissingEntrypoints,
    #[error(transparent)]
    Engine(#[from] BuildEngineError),
    #[error(transparent)]
    Package(#[from] PluginPackageError),
    #[error(transparent)]
    DioxusManifest(#[from] DioxusManifestError),
    #[error(transparent)]
    Path(#[from] NormalizedPathError),
}

/// Orchestrates building browser and server artifacts into a plugin directory.
pub struct PluginBuildService {
    engine: Arc<dyn BuildEngine>,
    packages: Arc<dyn PluginPackageStore>,
    progress: Arc<dyn BuildProgress>,
}

impl PluginBuildService {
    pub fn new(
        engine: Arc<dyn BuildEngine>,
        packages: Arc<dyn PluginPackageStore>,
        progress: Arc<dyn BuildProgress>,
    ) -> Self {
        Self {
            engine,
            packages,
            progress,
        }
    }

    pub fn build(&self, request: &BuildRequest) -> Result<BuildOutput, PluginBuildError> {
        let invocation_dir = self.packages.current_dir()?;
        let project = self.engine.resolve_project(&request.project)?;

        self.engine.check_toolchain()?;

        let identity = PluginIdentity::new(request.name.clone(), project.version.clone());
        let manifest = BuildManifest::from(identity.clone());
        let base_path = manifest.base_path();

        let raw_output = request.output.as_ref().map_or_else(
            || project.default_output_dir(),
            |path| invocation_dir.join(path),
        );

        let output = NormalizedPath::try_from(raw_output)?;

        if self.packages.path_exists(output.as_path()) {
            return Err(PluginBuildError::OutputAlreadyExists(output));
        }

        let platform_dir = project.web_platform_dir();
        let public = platform_dir.join("public");
        let normalized_public = NormalizedPath::try_from(public.as_path())?;

        if output.starts_with(&normalized_public) {
            return Err(PluginBuildError::OutputInsidePublicDirectory);
        }

        self.packages
            .clean_public(&project.target_directory, &public)?;

        self.progress.building_web(&project.name, &project.version);
        self.engine.build_web(&project, &base_path)?;

        let manifest_bytes = self
            .packages
            .read_bytes(&platform_dir.join(".manifest.json"))?;

        let dioxus_manifest = DioxusManifest::from_slice(&manifest_bytes)?;
        let entrypoint = dioxus_manifest.resolve_entrypoint(&platform_dir, &project.bin)?;

        if !self.packages.is_file(&public.join("index.html")) {
            return Err(PluginBuildError::MissingIndexHtml);
        }

        if !self.packages.is_file(&public.join(&entrypoint.module))
            || !self.packages.is_file(&public.join(&entrypoint.wasm))
        {
            return Err(PluginBuildError::MissingEntrypoints);
        }

        self.progress.building_server(&project.name);

        let server_output = public.join(PluginFilePath::server_module());

        self.engine
            .build_server_component(&project, &server_output)?;

        self.packages
            .stage_output(&public, &manifest, output.as_path())?;

        Ok(BuildOutput {
            path: output,
            identity,
        })
    }
}
