#[cfg(feature = "server")]
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();

    let router = canopy::router().await?;
    let address = std::env::var("CANOPY_LISTEN").unwrap_or_else(|_| "127.0.0.1:3000".into());
    let listener = tokio::net::TcpListener::bind(address).await?;

    tracing::info!(address = %listener.local_addr()?, "listening");

    axum::serve(listener, router).await?;

    Ok(())
}

#[cfg(not(feature = "server"))]
fn main() {
    canopy::launch(canopy::App);
}
