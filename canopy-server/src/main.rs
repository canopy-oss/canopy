#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();

    let config = canopy_server::Config::load()?;
    let router = canopy_server::router_with_config(&config).await?;
    let listener = tokio::net::TcpListener::bind(config.listen).await?;

    tracing::info!(address = %listener.local_addr()?, "listening");

    axum::serve(listener, router).await?;

    Ok(())
}
