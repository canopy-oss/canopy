use anyhow::{Context, bail};
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Command {
    Serve,
    Migrate,
    Worker,
    TenantSetup { slug: Option<String>, open: bool },
}

impl Command {
    fn parse<I, S>(args: I) -> anyhow::Result<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let collected: Vec<String> = args.into_iter().map(|s| s.as_ref().to_owned()).collect();

        match collected.as_slice() {
            [] => Ok(Self::Serve),
            [cmd] if cmd == "serve" => Ok(Self::Serve),
            [cmd] if cmd == "migrate" => Ok(Self::Migrate),
            [cmd] if cmd == "worker" => Ok(Self::Worker),
            [cmd, sub, rest @ ..] if cmd == "tenant" && sub == "setup" => {
                let mut slug = None;
                let mut open = false;

                for arg in rest {
                    if arg == "--open" {
                        open = true;
                    } else if arg.starts_with('-') {
                        bail!(
                            "unknown flag `{arg}` (usage: canopy-server tenant setup [slug] [--open])"
                        );
                    } else if slug.is_none() {
                        slug = Some(arg.clone());
                    } else {
                        bail!("usage: canopy-server tenant setup [slug] [--open]");
                    }
                }

                Ok(Self::TenantSetup { slug, open })
            }
            _ => bail!("usage: canopy-server [serve|migrate|worker|tenant setup [slug] [--open]]"),
        }
    }
}

fn open_in_browser(url: &str) -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    let status = std::process::Command::new("open")
        .arg(url)
        .status()
        .context("launch browser via `open`")?;

    #[cfg(target_os = "linux")]
    let status = std::process::Command::new("xdg-open")
        .arg(url)
        .status()
        .context("launch browser via `xdg-open`")?;

    #[cfg(target_os = "windows")]
    let status = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .status()
        .context("launch browser via `start`")?;

    if !status.success() {
        bail!("browser launcher exited with {status}");
    }

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let command = Command::parse(std::env::args().skip(1))?;
    let config = canopy_server::Config::load()?;

    canopy_server::init_tracing(config.log_format)?;

    match command {
        Command::Migrate => canopy_server::run_migrations(&config).await,
        Command::TenantSetup { slug, open } => {
            let link = canopy_server::create_tenant_setup_link(&config, slug.as_deref()).await?;

            println!(
                "Passkey setup link for tenant `{}` ({}):",
                link.tenant_slug, link.display_name
            );
            println!("  {}", link.url);
            println!("Expires at: {}", link.expires_at.to_rfc3339());

            if open {
                open_in_browser(&link.url)?;
            }

            Ok(())
        }
        Command::Worker => {
            let shutdown = CancellationToken::new();
            let signal_token = shutdown.clone();

            tokio::spawn(
                async move {
                    shutdown_signal().await;
                    tracing::info!("received shutdown signal, draining worker");
                    signal_token.cancel();
                }
                .instrument(tracing::info_span!(parent: None, "shutdown_listener")),
            );

            canopy_server::run_worker(&config, shutdown).await
        }
        Command::Serve => {
            let shutdown = CancellationToken::new();
            let router = canopy_server::router_with_shutdown(&config, shutdown.clone()).await?;
            let listener = tokio::net::TcpListener::bind(config.listen).await?;

            tracing::info!(address = %listener.local_addr()?, "listening");

            let signal_token = shutdown.clone();

            axum::serve(listener, router)
                .with_graceful_shutdown(async move {
                    shutdown_signal().await;
                    tracing::info!("received shutdown signal, draining server");
                    signal_token.cancel();
                })
                .await?;

            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Command;

    #[test]
    fn parses_server_subcommands_with_serve_default() {
        assert_eq!(Command::parse::<_, &str>([]).unwrap(), Command::Serve);
        assert_eq!(Command::parse(["serve"]).unwrap(), Command::Serve);
        assert_eq!(Command::parse(["migrate"]).unwrap(), Command::Migrate);
        assert_eq!(Command::parse(["worker"]).unwrap(), Command::Worker);

        assert_eq!(
            Command::parse(["tenant", "setup"]).unwrap(),
            Command::TenantSetup {
                slug: None,
                open: false,
            }
        );

        assert_eq!(
            Command::parse(["tenant", "setup", "personal", "--open"]).unwrap(),
            Command::TenantSetup {
                slug: Some("personal".into()),
                open: true,
            }
        );

        assert_eq!(
            Command::parse(["tenant", "setup", "--open"]).unwrap(),
            Command::TenantSetup {
                slug: None,
                open: true,
            }
        );

        assert!(Command::parse(["unknown"]).is_err());
        assert!(Command::parse(["serve", "extra"]).is_err());
        assert!(Command::parse(["tenant", "setup", "--bad"]).is_err());
    }
}
