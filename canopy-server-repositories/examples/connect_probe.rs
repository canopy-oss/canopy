//! Manual probe: `cargo run -p canopy-server-repositories --example connect_probe`
use std::time::Duration;

use canopy_server_repositories::object_store::{CompositeKey, Key, ObjectRepository, Put};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let url = std::env::var("CANOPY_SURREAL_URL").unwrap_or_else(|_| "ws://127.0.0.1:8000".into());
    println!("[1] connecting to {url} ...");
    let started = std::time::Instant::now();
    let repo = tokio::time::timeout(Duration::from_secs(15), async {
        canopy_server_repositories::surreal_db::SurrealObjectRepository::connect_url(
            &url, "canopy", "canopy",
        )
        .await
    })
    .await;
    println!("[1] connect done in {:?}", started.elapsed());
    match repo {
        Ok(Ok(repo)) => {
            println!("[2] connected; writing probe object ...");
            let put = Put {
                key: CompositeKey {
                    collection_key: Key::new("probe".into()),
                    range_key: Some(Key::new("x".into())),
                },
                value: serde_json::json!({ "v": 1 }),
            };
            let obj = repo.put(put).await?;
            println!(
                "[2] put ok, revision {} in {:?}",
                obj.revision,
                started.elapsed()
            );
            Ok(())
        }
        Ok(Err(e)) => Err(anyhow::anyhow!("connect error: {e}")),
        Err(_) => Err(anyhow::anyhow!("connect timed out after 15s")),
    }
}
