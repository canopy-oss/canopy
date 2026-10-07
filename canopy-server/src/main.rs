mod app;
mod config;
mod plugin;
mod routes;
mod state;

use std::net::SocketAddr;

use tracing::info;
use tracing_subscriber::{EnvFilter, fmt};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("canopy_server=info,tower_http=info"));

    fmt().with_env_filter(filter).with_target(false).init();

    let mut args = std::env::args_os().skip(1);
    let config_path = match args.next() {
        None => std::path::PathBuf::from("canopy.toml"),
        Some(flag) if flag == "--config" => args
            .next()
            .map(std::path::PathBuf::from)
            .ok_or_else(|| anyhow::anyhow!("--config requires a path"))?,
        Some(_) => anyhow::bail!("usage: canopy-server [--config PATH]"),
    };
    anyhow::ensure!(
        args.next().is_none(),
        "usage: canopy-server [--config PATH]"
    );
    let config = config::Config::load(&config_path)?;
    // Install signal handlers before plugin downloads and database connections,
    // so an interrupted startup exits cleanly too.
    let mut shutdown = Box::pin(shutdown_signal());
    let state = tokio::select! {
        biased;
        () = &mut shutdown => return Ok(()),
        result = state::AppState::new(&config) => result?,
    };

    let addr: SocketAddr = std::env::var("CANOPY_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:3000".into())
        .parse()?;

    let listener = tokio::net::TcpListener::bind(addr).await?;

    info!("listening on http://{}", listener.local_addr()?);

    axum::serve(listener, app::router(state))
        .with_graceful_shutdown(shutdown)
        .await?;

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("install Ctrl-C signal handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("install SIGTERM signal handler")
            .recv()
            .await;
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => info!("received Ctrl-C, shutting down"),
        () = terminate => info!("received SIGTERM, shutting down"),
    }
}

#[cfg(test)]
mod tests;
