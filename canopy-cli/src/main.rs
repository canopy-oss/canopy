use clap::Parser;
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    canopy_cli::run(canopy_cli::Cli::parse()).await
}
