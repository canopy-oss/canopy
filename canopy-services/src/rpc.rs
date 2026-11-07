use std::time::Duration;

use anyhow::{Context, ensure};
use canopy_server_repositories::plugin_store::PluginRepository;
use serde_json::Value;
use tokio::{io::AsyncReadExt, sync::Semaphore};
use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

wasmtime::component::bindgen!({
    path: "../canopy-plugin/wit/canopy-server-plugin.wit",
    world: "canopy-server-plugin",
    exports: { default: async },
});

use exports::canopy::server_plugin::server_plugin_runtime::PluginError;

const MAX_COMPONENT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
const EXECUTION_FUEL: u64 = 10_000_000;

/// The configured root is immutable for this process. Retain its compiled component
/// and resolved imports so requests never download, read, or compile Wasm again.
pub struct RpcService {
    engine: Engine,
    prepared: CanopyServerPluginPre<ExecutionState>,
    permits: Semaphore,
}

#[derive(Debug, thiserror::Error)]
pub enum RpcServiceError {
    #[error("unknown plugin function: {0}")]
    InvalidFunction(String),
    #[error("invalid plugin arguments: {0}")]
    InvalidArguments(String),
    #[error("RPC payload exceeds the 1 MiB limit")]
    PayloadTooLarge,
    #[error("plugin execution capacity is exhausted")]
    Busy,
    #[error("plugin execution timed out")]
    Timeout,
    #[error("plugin execution failed: {0}")]
    Execution(#[from] anyhow::Error),
}

impl From<wasmtime::Error> for RpcServiceError {
    fn from(error: wasmtime::Error) -> Self {
        Self::Execution(error.into())
    }
}

struct ExecutionState {
    wasi: WasiCtx,
    table: ResourceTable,
    limits: StoreLimits,
}

impl WasiView for ExecutionState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl RpcService {
    pub async fn new(plugins: &dyn PluginRepository) -> anyhow::Result<Self> {
        let mut config = Config::new();
        config.consume_fuel(true);
        let engine = Engine::new(&config)?;
        let mut linker = Linker::new(&engine);
        wasmtime_wasi::p2::add_to_linker_async(&mut linker)?;
        let root = plugins.root().await?;

        let prepared = {
            let path = &root.server_component;
            let asset = plugins
                .asset(&root.name, &root.version, path)
                .await?
                .context("server component missing from the verified inventory")?;
            ensure!(
                asset.size <= MAX_COMPONENT_BYTES,
                "server component exceeds 64 MiB"
            );
            let reader = plugins
                .open(&root.name, &root.version, path)
                .await?
                .context("server component missing from the plugin cache")?;
            let mut bytes = Vec::new();
            reader
                .take(MAX_COMPONENT_BYTES + 1)
                .read_to_end(&mut bytes)
                .await?;
            ensure!(
                bytes.len() as u64 == asset.size
                    && canopy_plugin_package::digest(&bytes) == asset.digest,
                "cached server component failed integrity verification"
            );

            let compile_engine = engine.clone();
            let component =
                tokio::task::spawn_blocking(move || Component::new(&compile_engine, bytes))
                    .await??;
            let prepared = CanopyServerPluginPre::new(linker.instantiate_pre(&component)?)?;
            tracing::info!(plugin = %root.name, digest = %root.digest, "compiled server plugin");

            prepared
        };

        Ok(Self {
            engine,
            prepared,
            permits: Semaphore::new(16),
        })
    }

    pub async fn invoke(&self, function: &str, data: Value) -> Result<Value, RpcServiceError> {
        if function.is_empty() || function.len() > 128 {
            return Err(RpcServiceError::InvalidFunction(function.to_owned()));
        }

        let prepared = &self.prepared;
        let args = serde_json::to_string(&data).map_err(anyhow::Error::from)?;
        if args.len() > MAX_PAYLOAD_BYTES {
            return Err(RpcServiceError::PayloadTooLarge);
        }

        let _permit = self
            .permits
            .try_acquire()
            .map_err(|_| RpcServiceError::Busy)?;
        let state = ExecutionState {
            wasi: WasiCtx::builder()
                .allow_tcp(false)
                .allow_udp(false)
                .allow_ip_name_lookup(false)
                .build(),
            table: ResourceTable::new(),
            limits: StoreLimitsBuilder::new()
                .memory_size(64 * 1024 * 1024)
                .table_elements(10_000)
                .instances(16)
                .memories(4)
                .tables(4)
                .trap_on_grow_failure(true)
                .build(),
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store.set_fuel(EXECUTION_FUEL)?;
        store.fuel_async_yield_interval(Some(10_000))?;

        let result = tokio::time::timeout(Duration::from_secs(5), async {
            let instance = prepared.instantiate_async(&mut store).await?;
            instance
                .canopy_server_plugin_server_plugin_runtime()
                .call_invoke(&mut store, function, &args)
                .await
        })
        .await
        .map_err(|_| RpcServiceError::Timeout)??;
        let output = result.map_err(|error| match error {
            PluginError::InvalidName(name) => RpcServiceError::InvalidFunction(name),
            PluginError::IncompatibleArgs(message) => RpcServiceError::InvalidArguments(message),
            PluginError::RuntimeError(message) => {
                RpcServiceError::Execution(anyhow::anyhow!(message))
            }
        })?;
        if output.len() > MAX_PAYLOAD_BYTES {
            return Err(RpcServiceError::Execution(anyhow::anyhow!(
                "plugin response exceeds 1 MiB"
            )));
        }

        serde_json::from_str(&output)
            .context("plugin returned invalid JSON")
            .map_err(Into::into)
    }
}
