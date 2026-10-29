use std::{sync::Arc, time::Duration};

use moka::future::Cache;
use surrealdb::{
    Surreal,
    engine::remote::ws::{Client, Ws, Wss},
};

pub mod object_store;
pub mod pending_login;
pub mod tenant;
pub mod user;

#[derive(Clone)]
pub struct SurrealClientPool {
    client: Arc<Surreal<Client>>,
    tenant_cache: Cache<String, Arc<Surreal<Client>>>,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub max_capacity: u64,
    pub idle_time: Duration,
}

impl SurrealClientPool {
    pub async fn connect(url: &str, config: Config) -> Result<Self, surrealdb::Error> {
        let db: Surreal<Client> = if let Some(endpoint) = url.strip_prefix("wss://") {
            Surreal::new::<Wss>(endpoint).await?
        } else {
            let endpoint = url.strip_prefix("ws://").unwrap_or(url);
            Surreal::new::<Ws>(endpoint).await?
        };

        Ok(Self::new(db, config))
    }

    pub fn new(db: Surreal<Client>, config: Config) -> SurrealClientPool {
        SurrealClientPool {
            client: Arc::new(db),
            tenant_cache: Cache::builder()
                .max_capacity(config.max_capacity)
                .time_to_idle(config.idle_time)
                .build(),
        }
    }

    pub async fn client(
        &self,
        namespace: &str,
        database: &str,
    ) -> Result<Arc<Surreal<Client>>, surrealdb::Error> {
        let key = format!("namespace#{namespace}#db#{database}");

        self.tenant_cache
            .try_get_with_by_ref(&key, async {
                let db = self.client.as_ref().clone();
                db.use_ns(namespace).use_db(database).await?;

                Ok::<Arc<Surreal<Client>>, surrealdb::Error>(Arc::new(db))
            })
            .await
            .map_err(|err| (*err).clone())
    }
}
