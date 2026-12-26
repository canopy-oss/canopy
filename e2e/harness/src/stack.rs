//! Matrix-aware ephemeral Canopy stack launcher (`local` SQLite vs `distributed` Postgres+Redis).

use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use canopy_server::Config;
use canopy_server_repositories_seaorm::{
    connect,
    entities::{tenant, user},
};
use chrono::Utc;
use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, Statement};
use serde_json::{Value, json};
use tempfile::TempDir;
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use url::Url;
use uuid::Uuid;

use crate::{
    acp::EmbeddedAcpHttpAgent,
    client::TestHttpClient,
    oidc::{CLIENT_ID, CLIENT_SECRET, EmbeddedOidcIdp},
    plugins::ensure_default_plugins_dir,
};

/// Deployment topology matrix profile for E2E runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatrixProfile {
    /// Single `canopy-server` with SQLite, local in-memory event bus, disk storage, and embedded worker.
    Local,
    /// Two `canopy-server` nodes (`worker.enabled = false`) + standalone `worker` backed by PostgreSQL + Redis.
    Distributed,
}

impl MatrixProfile {
    /// Resolves the active profile from `CANOPY_E2E_PROFILE` (`local` or `distributed`), defaulting to `local`.
    pub fn from_env() -> Self {
        match std::env::var("CANOPY_E2E_PROFILE")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "distributed" | "postgres" | "ha" => Self::Distributed,
            _ => Self::Local,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Distributed => "distributed",
        }
    }
}

/// Configuration options for starting a [`TestStack`].
#[derive(Debug, Clone)]
pub struct TestStackOptions {
    pub profile: MatrixProfile,
    pub interactive_idp: bool,
    pub load_default_plugins: bool,
    pub allow_stdio_agents: bool,
}

impl Default for TestStackOptions {
    fn default() -> Self {
        Self {
            profile: MatrixProfile::from_env(),
            interactive_idp: false,
            load_default_plugins: true,
            allow_stdio_agents: true,
        }
    }
}

/// Seeded tenant and user IDs created during stack initialization.
#[derive(Debug, Clone)]
pub struct SeededTenant {
    pub slug: String,
    pub tenant_id: Uuid,
    pub alice_owner_id: Uuid,
    pub bob_admin_id: Uuid,
    pub charlie_member_id: Uuid,
    pub diana_member_id: Uuid,
}

struct BackingServices {
    database_url: String,
    redis_url: Option<String>,
    redis_prefix: Option<String>,
    _pg_container: Option<ContainerAsync<GenericImage>>,
    _redis_container: Option<ContainerAsync<GenericImage>>,
}

/// Running full-stack Canopy environment bound to ephemeral loopback ports.
pub struct TestStack {
    pub profile: MatrixProfile,
    pub data_dir: TempDir,
    pub config_path: PathBuf,
    pub primary_url: String,
    pub secondary_url: String,
    pub public_origin: String,
    pub database_url: String,
    pub idp: EmbeddedOidcIdp,
    pub acp_agent: EmbeddedAcpHttpAgent,
    pub acme: SeededTenant,
    pub beta: SeededTenant,
    pub passkey_tenant_id: Uuid,
    pub passkey_owner_id: Uuid,
    pub server_config: Config,
    shutdown: CancellationToken,
    _backing: BackingServices,
}

impl TestStack {
    /// Starts a [`TestStack`] using `CANOPY_E2E_PROFILE` (`local` by default).
    pub async fn start() -> Result<Self> {
        Self::start_with_options(TestStackOptions::default()).await
    }

    /// Starts a [`TestStack`] with explicit options.
    pub fn start_with_options(
        options: TestStackOptions,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Self>> + Send>> {
        Box::pin(Self::start_with_options_inner(options))
    }

    async fn start_with_options_inner(options: TestStackOptions) -> Result<Self> {
        let data_dir = tempfile::tempdir().context("create stack temp data dir")?;
        let plugins_dir = if options.load_default_plugins {
            Some(ensure_default_plugins_dir().await?)
        } else {
            None
        };

        let idp = EmbeddedOidcIdp::start(options.interactive_idp).await?;
        let acp_agent = EmbeddedAcpHttpAgent::start().await?;
        let backing = prepare_backing_services(options.profile, data_dir.path()).await?;

        let primary_listener = TcpListener::bind("127.0.0.1:0").await?;
        let primary_addr = primary_listener.local_addr()?;
        let public_origin = format!("http://localhost:{}", primary_addr.port());
        let primary_url = public_origin.clone();

        let secondary_listener = if options.profile == MatrixProfile::Distributed {
            Some(TcpListener::bind("127.0.0.1:0").await?)
        } else {
            None
        };

        let secondary_url = match &secondary_listener {
            Some(listener) => format!("http://localhost:{}", listener.local_addr()?.port()),
            None => primary_url.clone(),
        };

        let config_path = data_dir.path().join("canopy.toml");

        let toml_text = render_config_toml(
            primary_addr,
            &public_origin,
            &backing,
            data_dir.path(),
            plugins_dir.as_deref(),
            idp.issuer_url(),
            options.profile == MatrixProfile::Local,
            options.allow_stdio_agents,
        );

        fs::write(&config_path, &toml_text).context("write canopy.toml")?;

        let mut base_config: Config = toml::from_str(&toml_text).context("parse canopy.toml")?;
        base_config.data_dir = data_dir.path().to_path_buf();

        let shutdown = CancellationToken::new();

        match options.profile {
            MatrixProfile::Local => {
                let router = canopy_server::router_with_shutdown(&base_config, shutdown.clone())
                    .await
                    .context("start local canopy-server")?;

                spawn_axum(primary_listener, router, shutdown.clone());
            }
            MatrixProfile::Distributed => {
                // Distributed topology: run one-shot migrations, start standalone worker, then two stateless API nodes.
                canopy_server::run_migrations(&base_config)
                    .await
                    .context("run distributed migrations")?;

                let mut node_config = base_config.clone();
                node_config.database.migrate_on_startup = false;
                node_config.worker.enabled = false;

                let worker_config = node_config.clone();
                let worker_shutdown = shutdown.clone();

                tokio::spawn(async move {
                    if let Err(err) =
                        canopy_server::run_worker(&worker_config, worker_shutdown).await
                    {
                        tracing::error!(%err, "e2e standalone worker exited with error");
                    }
                });

                let router_a = canopy_server::router_with_shutdown(&node_config, shutdown.clone())
                    .await
                    .context("start distributed canopy-server node A")?;

                let router_b = canopy_server::router_with_shutdown(&node_config, shutdown.clone())
                    .await
                    .context("start distributed canopy-server node B")?;

                spawn_axum(primary_listener, router_a, shutdown.clone());

                if let Some(sec_listener) = secondary_listener {
                    spawn_axum(sec_listener, router_b, shutdown.clone());
                }
            }
        }

        wait_until_healthy(&primary_url).await?;

        if secondary_url != primary_url {
            wait_until_healthy(&secondary_url).await?;
        }

        let (acme, beta, passkey_tenant_id, passkey_owner_id) =
            seed_users(&backing.database_url).await?;

        let database_url = backing.database_url.clone();

        Ok(Self {
            profile: options.profile,
            data_dir,
            config_path,
            primary_url,
            secondary_url,
            public_origin,
            database_url,
            idp,
            acp_agent,
            acme,
            beta,
            passkey_tenant_id,
            passkey_owner_id,
            server_config: base_config,
            shutdown,
            _backing: backing,
        })
    }

    pub fn client(&self) -> TestHttpClient {
        TestHttpClient::new(&self.primary_url, &self.public_origin)
    }

    pub fn secondary_client(&self) -> TestHttpClient {
        TestHttpClient::new(&self.secondary_url, &self.public_origin)
    }

    /// Logs in a persona (`alice`, `bob`, `charlie`, `diana`) into `tenant_slug` via the embedded OIDC IdP.
    pub async fn login(&self, tenant_slug: &str, persona: &str) -> Result<TestHttpClient> {
        self.client().login_oidc(tenant_slug, persona).await
    }

    /// Mints an administrative service-account API token for `acme` via Alice's OIDC session.
    pub async fn mint_admin_token(
        &self,
        tenant_slug: &str,
        scopes: &[&str],
    ) -> Result<(Uuid, String)> {
        let alice = self.login(tenant_slug, "alice").await?;

        let create_sa = alice
            .post_json(
                "/api/service-accounts",
                &json!({
                    "display_name": format!("e2e-bot-{}", Uuid::new_v4().simple()),
                    "description": "E2E automation service account",
                    "role": "admin",
                }),
            )
            .await?;

        if !create_sa.status().is_success() {
            bail!(
                "create service account failed ({}): {}",
                create_sa.status(),
                create_sa.text().await.unwrap_or_default()
            );
        }

        let sa: Value = create_sa.json().await?;
        let sa_id: Uuid = sa["id"].as_str().context("missing sa id")?.parse()?;

        let create_tok = alice
            .post_json(
                &format!("/api/service-accounts/{sa_id}/tokens"),
                &json!({
                    "name": "e2e-token",
                    "scopes": scopes,
                }),
            )
            .await?;

        if !create_tok.status().is_success() {
            bail!(
                "create service account token failed ({}): {}",
                create_tok.status(),
                create_tok.text().await.unwrap_or_default()
            );
        }

        let tok_json: Value = create_tok.json().await?;
        let raw_token = tok_json["token"]
            .as_str()
            .context("missing raw token")?
            .to_owned();

        Ok((sa_id, raw_token))
    }

    /// Issues a one-time passkey setup link for the `local-passkey` tenant.
    pub async fn issue_passkey_setup_link(&self) -> Result<String> {
        let link =
            canopy_server::create_tenant_setup_link(&self.server_config, Some("local-passkey"))
                .await?;

        Ok(link.url)
    }

    /// Discovers the tenant's root plugin instance ID via `/api/client/bootstrap`.
    pub async fn root_plugin_instance_id(&self, client: &TestHttpClient) -> Result<Uuid> {
        let resp = client.get("/api/client/bootstrap").await?;

        if !resp.status().is_success() {
            bail!(
                "bootstrap failed ({}): {}",
                resp.status(),
                resp.text().await.unwrap_or_default()
            );
        }

        let body: Value = resp.json().await?;
        let id = body["root_plugin"]["instance_id"]
            .as_str()
            .context("missing root_plugin.instance_id")?
            .parse()?;

        Ok(id)
    }
}

impl Drop for TestStack {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

/// Zero-config local passkey Canopy server (`default` passkey tenant, no `canopy.toml`).
pub struct ZeroconfStack {
    pub data_dir: TempDir,
    pub base_url: String,
    pub setup_url: String,
    pub server_config: Config,
    shutdown: CancellationToken,
}

impl ZeroconfStack {
    pub fn start(
        load_default_plugins: bool,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Self>> + Send>> {
        Box::pin(Self::start_inner(load_default_plugins))
    }

    async fn start_inner(load_default_plugins: bool) -> Result<Self> {
        let data_dir = tempfile::tempdir().context("create zeroconf temp dir")?;
        let db_path = data_dir.path().join("canopy.db");
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let origin = format!("http://localhost:{}", addr.port());

        let mut config = Config {
            listen: addr,
            allow_insecure_loopback: true,
            zeroconf_local: true,
            public_origin: origin.parse()?,
            data_dir: data_dir.path().to_path_buf(),
            object_storage: canopy_services::object_storage::ObjectStorageConfig::Disk {
                directory: data_dir.path().join("files"),
            },
            ..Config::default()
        };

        config.database.url = format!("sqlite://{}", db_path.display());
        config.database.migrate_on_startup = true;
        config.plugin_cache.directory = data_dir.path().join("plugin-cache");
        config.default_plugins.include_shipped = false;

        if load_default_plugins {
            config.default_plugins.directory = Some(ensure_default_plugins_dir().await?);
        }

        let shutdown = CancellationToken::new();
        let router = canopy_server::router_with_shutdown(&config, shutdown.clone()).await?;
        spawn_axum(listener, router, shutdown.clone());
        wait_until_healthy(&origin).await?;

        let setup_link = canopy_server::create_tenant_setup_link(&config, None).await?;

        Ok(Self {
            data_dir,
            base_url: origin,
            setup_url: setup_link.url,
            server_config: config,
            shutdown,
        })
    }

    pub fn client(&self) -> TestHttpClient {
        TestHttpClient::new(&self.base_url, &self.base_url)
    }
}

impl Drop for ZeroconfStack {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

fn spawn_axum(listener: TcpListener, router: axum::Router, shutdown: CancellationToken) {
    tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move {
                shutdown.cancelled().await;
            })
            .await;
    });
}

async fn wait_until_healthy(base_url: &str) -> Result<()> {
    let client = reqwest::Client::new();
    let health_url = format!("{base_url}/api/health");

    for _ in 0..100 {
        if let Ok(resp) = client.get(&health_url).send().await
            && resp.status().is_success()
        {
            return Ok(());
        }

        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    bail!("canopy-server at {base_url} did not become healthy in time")
}

async fn prepare_backing_services(
    profile: MatrixProfile,
    data_dir: &Path,
) -> Result<BackingServices> {
    match profile {
        MatrixProfile::Local => {
            let db_path = data_dir.join("canopy.db");

            Ok(BackingServices {
                database_url: format!("sqlite://{}", db_path.display()),
                redis_url: None,
                redis_prefix: None,
                _pg_container: None,
                _redis_container: None,
            })
        }
        MatrixProfile::Distributed => {
            let (base_pg_url, pg_container) = if let Some(url) =
                std::env::var("CANOPY_E2E_DATABASE_URL")
                    .ok()
                    .filter(|v| !v.trim().is_empty())
            {
                (url, None)
            } else {
                let container = GenericImage::new("postgres", "17-alpine")
                    .with_exposed_port(5432.tcp())
                    .with_env_var("POSTGRES_USER", "canopy")
                    .with_env_var("POSTGRES_PASSWORD", "canopy")
                    .with_env_var("POSTGRES_DB", "canopy")
                    .start()
                    .await
                    .context("start PostgreSQL testcontainer (requires Docker or CANOPY_E2E_DATABASE_URL)")?;

                let host = container.get_host().await?;
                let port = container.get_host_port_ipv4(5432.tcp()).await?;
                let url = format!("postgresql://canopy:canopy@{host}:{port}/canopy");

                (url, Some(container))
            };

            let isolated_db_url = create_isolated_postgres_db(&base_pg_url).await?;

            let (redis_url, redis_container) = if let Some(url) =
                std::env::var("CANOPY_E2E_REDIS_URL")
                    .ok()
                    .filter(|v| !v.trim().is_empty())
            {
                (url, None)
            } else {
                let container = GenericImage::new("redis", "7-alpine")
                    .with_exposed_port(6379.tcp())
                    .with_wait_for(WaitFor::message_on_stdout("Ready to accept connections"))
                    .start()
                    .await
                    .context(
                        "start Redis testcontainer (requires Docker or CANOPY_E2E_REDIS_URL)",
                    )?;

                let host = container.get_host().await?;
                let port = container.get_host_port_ipv4(6379.tcp()).await?;
                let url = format!("redis://{host}:{port}");

                (url, Some(container))
            };

            let prefix = format!("canopy:e2e:{}", Uuid::new_v4().simple());

            Ok(BackingServices {
                database_url: isolated_db_url,
                redis_url: Some(redis_url),
                redis_prefix: Some(prefix),
                _pg_container: pg_container,
                _redis_container: redis_container,
            })
        }
    }
}

async fn create_isolated_postgres_db(admin_url: &str) -> Result<String> {
    let db_name = format!("canopy_e2e_{}", Uuid::new_v4().simple());

    let admin_db = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Ok(conn) = connect(admin_url).await {
                break conn;
            }

            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .context("PostgreSQL startup timed out")?;

    admin_db
        .execute_raw(Statement::from_string(
            sea_orm::DatabaseBackend::Postgres,
            format!("CREATE DATABASE \"{db_name}\""),
        ))
        .await
        .with_context(|| format!("create isolated postgres db {db_name}"))?;

    let mut parsed = Url::parse(admin_url)?;
    parsed.set_path(&format!("/{db_name}"));

    Ok(parsed.into())
}

#[allow(clippy::too_many_arguments)]
fn render_config_toml(
    listen: SocketAddr,
    public_origin: &str,
    backing: &BackingServices,
    data_dir: &Path,
    plugins_dir: Option<&Path>,
    oidc_issuer: &str,
    embedded_worker: bool,
    allow_stdio: bool,
) -> String {
    let cache_dir = data_dir.join("plugin-cache");
    let files_dir = data_dir.join("files");

    let mut toml = format!(
        r#"listen = "{listen}"
allow_insecure_loopback = true
public_origin = "{public_origin}"

[database]
url = "{db_url}"
migrate_on_startup = true
sweep_expired = false

[plugin_cache]
directory = "{cache_dir}"

[object_storage]
backend = "disk"
directory = "{files_dir}"

[agents]
allow_stdio = {allow_stdio}

[worker]
enabled = {embedded_worker}

[worker.queue]
poll_interval = "50ms"

[default_plugins]
include_shipped = false
"#,
        db_url = escape_toml(&backing.database_url),
        cache_dir = escape_toml(&cache_dir.display().to_string()),
        files_dir = escape_toml(&files_dir.display().to_string()),
    );

    if let Some(dir) = plugins_dir {
        toml.push_str(&format!(
            "directory = \"{}\"\n",
            escape_toml(&dir.display().to_string()),
        ));
    }

    if let (Some(redis_url), Some(prefix)) = (&backing.redis_url, &backing.redis_prefix) {
        toml.push_str(&format!(
            r#"
[event_bus]
backend = "redis"
url = "{redis_url}"
channel_prefix = "{prefix}"
"#
        ));
    }

    toml.push_str(&format!(
        r#"
[[tenants]]
slug = "acme"

[tenants.auth]
type = "oidc"
issuer_url = "{oidc_issuer}"
client_id = "{CLIENT_ID}"
client_secret = "{CLIENT_SECRET}"

[[tenants]]
slug = "beta"

[tenants.auth]
type = "oidc"
issuer_url = "{oidc_issuer}"
client_id = "{CLIENT_ID}"
client_secret = "{CLIENT_SECRET}"

[[tenants]]
slug = "local-passkey"

[tenants.auth]
type = "passkey"

[[tenants]]
slug = "disabled-tenant"

[tenants.auth]
type = "disabled"
"#
    ));

    toml
}

fn escape_toml(raw: &str) -> String {
    raw.replace('\\', "\\\\").replace('"', "\\\"")
}

async fn seed_users(database_url: &str) -> Result<(SeededTenant, SeededTenant, Uuid, Uuid)> {
    let db = connect(database_url).await?;
    let now = Utc::now();

    let acme = seed_oidc_tenant(&db, "acme", 0x100, now).await?;
    let beta = seed_oidc_tenant(&db, "beta", 0x200, now).await?;

    let passkey_tenant = tenant::Entity::find()
        .filter(tenant::Column::Slug.eq("local-passkey"))
        .one(&db)
        .await?
        .context("local-passkey tenant missing")?;

    let existing_owner = user::Entity::find()
        .filter(user::Column::TenantId.eq(passkey_tenant.id))
        .filter(user::Column::Kind.eq(user::Kind::Human))
        .one(&db)
        .await?;

    let passkey_owner_id = match existing_owner {
        Some(owner) => owner.id,
        None => {
            let passkey_owner_id = Uuid::from_u128(0x300 + 1);

            let passkey_owner = user::Model {
                tenant_id: passkey_tenant.id,
                id: passkey_owner_id,
                kind: user::Kind::Human,
                status: user::Status::Active,
                role: user::Role::Owner,
                revision: 1,
                display_name: "Local Owner".into(),
                email: Some("owner@localhost".into()),
                email_key: Some("owner@localhost".into()),
                email_verified: true,
                description: None,
                system_prompt: None,
                agent_transport: None,
                created_by: None,
                created_at: now,
                profile_synced_at: now,
            };

            user::Entity::insert(user::ActiveModel::from(passkey_owner))
                .exec(&db)
                .await?;

            passkey_owner_id
        }
    };

    Ok((acme, beta, passkey_tenant.id, passkey_owner_id))
}

async fn seed_oidc_tenant(
    db: &sea_orm::DatabaseConnection,
    slug: &str,
    id_base: u128,
    now: chrono::DateTime<Utc>,
) -> Result<SeededTenant> {
    let tenant_row = tenant::Entity::find()
        .filter(tenant::Column::Slug.eq(slug))
        .one(db)
        .await?
        .with_context(|| format!("tenant `{slug}` missing"))?;

    let seeds = [
        (
            0x02u128,
            "Alice Developer",
            "alice@example.test",
            user::Role::Owner,
        ),
        (
            0x03u128,
            "Bob Builder",
            "bob@example.test",
            user::Role::Admin,
        ),
        (
            0x04u128,
            "Charlie Designer",
            "charlie@example.test",
            user::Role::Member,
        ),
        (
            0x05u128,
            "Diana QA",
            "diana@example.test",
            user::Role::Member,
        ),
    ];

    for (offset, name, email, role) in seeds {
        let model = user::Model {
            tenant_id: tenant_row.id,
            id: Uuid::from_u128(id_base + offset),
            kind: user::Kind::Human,
            status: user::Status::Active,
            role,
            revision: 1,
            display_name: name.into(),
            email: Some(email.into()),
            email_key: Some(email.into()),
            email_verified: true,
            description: None,
            system_prompt: None,
            agent_transport: None,
            created_by: None,
            created_at: now,
            profile_synced_at: now,
        };

        user::Entity::insert(user::ActiveModel::from(model))
            .exec(db)
            .await?;
    }

    Ok(SeededTenant {
        slug: slug.to_owned(),
        tenant_id: tenant_row.id,
        alice_owner_id: Uuid::from_u128(id_base + 0x02),
        bob_admin_id: Uuid::from_u128(id_base + 0x03),
        charlie_member_id: Uuid::from_u128(id_base + 0x04),
        diana_member_id: Uuid::from_u128(id_base + 0x05),
    })
}
