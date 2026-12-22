use std::sync::Arc;

use canopy_cli::{
    Cli,
    build::PluginBuildService,
    client::CliContext,
    package::FsPluginPackageStore,
    publish::{OciPublisherFactory, PluginPublishService},
};
use clap::Parser;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let build_service = PluginBuildService::new();

    let publish_service = PluginPublishService::new(
        Arc::new(FsPluginPackageStore::new()),
        Arc::new(OciPublisherFactory::new()),
    );

    let ctx = CliContext::from_env()?;

    canopy_cli::run(Cli::parse(), &ctx, &build_service, &publish_service).await?;

    Ok(())
}
