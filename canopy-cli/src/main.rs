use std::sync::Arc;

use canopy_cli::{
    Cli,
    build::{DioxusCargoBuildEngine, PluginBuildService, StdoutBuildProgress},
    package::FsPluginPackageStore,
    publish::{OciPublisherFactory, PluginPublishService},
};
use clap::Parser;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let packages = Arc::new(FsPluginPackageStore::new());
    let engine = Arc::new(DioxusCargoBuildEngine::new());
    let progress = Arc::new(StdoutBuildProgress::new());
    let publishers = Arc::new(OciPublisherFactory::new());

    let build_service = PluginBuildService::new(engine, Arc::clone(&packages) as _, progress);
    let publish_service = PluginPublishService::new(packages, publishers);

    canopy_cli::run(Cli::parse(), &build_service, &publish_service).await?;

    Ok(())
}
