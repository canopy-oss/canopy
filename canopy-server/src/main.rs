mod app;
mod plugin;
mod routes;
mod state;

use std::net::SocketAddr;

use tracing::{info, warn};
use tracing_subscriber::{EnvFilter, fmt};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("canopy_server=info,tower_http=info"));

    fmt().with_env_filter(filter).with_target(false).init();

    let state = state::AppState::new().await?;

    let addr: SocketAddr = std::env::var("CANOPY_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:3000".into())
        .parse()?;

    let listener = tokio::net::TcpListener::bind(addr).await?;

    info!("listening on http://{}", listener.local_addr()?);

    axum::serve(listener, app::router(state))
        .with_graceful_shutdown(async {
            // Shut down on SIGINT/Ctrl-C.
            let _ = tokio::signal::ctrl_c().await;
            warn!("received SIGINT signal, shutting down");
        })
        .await?;

    Ok(())
}
