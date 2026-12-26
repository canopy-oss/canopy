use std::sync::Arc;

use canopy_cli::{
    Cli,
    add::{CliNpmPacker, PluginAddService},
    build::PluginBuildService,
    client::CliContext,
};
use clap::Parser;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let build_service = Arc::new(PluginBuildService::new());
    let add_service =
        PluginAddService::new(Arc::clone(&build_service), Arc::new(CliNpmPacker::new()));
    let ctx = CliContext::from_env()?;

    canopy_cli::run(Cli::parse(), &ctx, &build_service, &add_service).await?;

    Ok(())
}
