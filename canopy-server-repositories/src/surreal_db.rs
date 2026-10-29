use std::{sync::Arc, time::Duration};

use moka::future::Cache;
use surrealdb::{
    Surreal,
    engine::remote::ws::{Client, Ws, Wss},
};

pub mod object_store;
pub mod user;

#[derive(Clone)]
pub struct MultiTenantSurrealClient {
    client: Arc<Surreal<Client>>,
    tenant_cache: Cache<String, Arc<Surreal<Client>>>,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub max_capacity: u64,
    pub idle_time: Duration,
}

impl MultiTenantSurrealClient {
    pub async fn connect(url: &str, config: Config) -> Result<Self, surrealdb::Error> {
        let db: Surreal<Client> = if let Some(endpoint) = url.strip_prefix("wss://") {
            Surreal::new::<Wss>(endpoint).await?
        } else {
            let endpoint = url.strip_prefix("ws://").unwrap_or(url);
            Surreal::new::<Ws>(endpoint).await?
        };

        Ok(Self::new(db, config))
    }

    pub fn new(db: Surreal<Client>, config: Config) -> MultiTenantSurrealClient {
        MultiTenantSurrealClient {
            client: Arc::new(db),
            tenant_cache: Cache::builder()
                .max_capacity(config.max_capacity)
                .time_to_idle(config.idle_time)
                .build(),
        }
    }

    pub async fn client(&self, tenant_id: &str) -> Result<Arc<Surreal<Client>>, surrealdb::Error> {
        self.tenant_cache
            .try_get_with_by_ref(tenant_id, async {
                let db = self.client.as_ref().clone();

                db.use_ns(tenant_id).use_db("app").await?;

                Ok::<Arc<Surreal<Client>>, surrealdb::Error>(Arc::new(db))
            })
            .await
            .map_err(|err| (*err).clone())
    }
}
