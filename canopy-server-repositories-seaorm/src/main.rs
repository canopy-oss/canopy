use anyhow::{Context, Result, bail};

#[tokio::main]
async fn main() -> Result<()> {
    let mut check = false;

    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "--check" => check = true,
            "--help" | "-h" => {
                println!(
                    "Usage: canopy-migrate-seaorm [--check]\n\nUses CANOPY_SERVER_DATABASE_URL. --check validates without applying migrations."
                );

                return Ok(());
            }
            _ => bail!("unknown argument: {argument}"),
        }
    }

    let url = std::env::var("CANOPY_SERVER_DATABASE_URL")
        .context("CANOPY_SERVER_DATABASE_URL must be set")?;
    let pool = canopy_server_repositories_seaorm::connect(&url).await?;

    if check {
        canopy_server_repositories_seaorm::validate(&pool).await?;
        println!("Database schema is ready.");
    } else {
        canopy_server_repositories_seaorm::migrate(&pool).await?;
        println!("Database migrations are up to date.");
    }

    pool.close().await?;

    Ok(())
}
