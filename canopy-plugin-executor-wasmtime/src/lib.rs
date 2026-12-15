//! Wasmtime-backed [`PluginExecutor`] adapter for executing WASM server plugin components.

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use canopy_plugin_cache::{PluginCache, PluginFilePath, PluginIdentity};
use canopy_protocol::{
    PluginApiManifest, PluginPolicy,
    rpc::{PluginStatus, RpcCode},
};
use canopy_services::rpc::{
    CanopyPluginRuntime, EmittedPluginEvent, InvocationOutput, PluginData, PluginExecutor,
    PluginExecutorError, PluginInvocation,
};
use tokio::io::AsyncReadExt;
use wasmtime::{
    Cache, Config, Engine, Inlining, OptLevel, Store, StoreLimits, StoreLimitsBuilder,
    component::{Component, ResourceTable},
};
use wasmtime_wasi::{clocks::WasiClocksCtx, random::WasiRandomCtx};

mod error;
mod linker;
mod runtime;

pub use error::WasmtimeExecutorError;

use linker::CanopyWasmLinker;

wasmtime::component::bindgen!({
    path: "../canopy-plugin/wit/canopy-server-plugin.wit",
    world: "canopy-server-plugin",
    imports: { default: trappable },
    exports: { default: async },
});

use exports::canopy::server_plugin::server_plugin_runtime::{
    PluginError, PluginEvent, RequestContext,
};

const DEFAULT_INVOCATION_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_MAX_COMPONENT_BYTES: u64 = 64 * 1024 * 1024;
const DEFAULT_MAX_MEMORY_BYTES: usize = 64 * 1024 * 1024;
const DEFAULT_MAX_FUEL: u64 = 10_000_000;

/// Execution limits for [`WasmtimePluginExecutor`].
#[derive(Debug, Clone)]
pub struct WasmtimeExecutorConfig {
    pub invocation_timeout: Duration,
    pub max_component_bytes: u64,
    pub max_memory_bytes: usize,
    pub max_fuel: u64,
}

impl Default for WasmtimeExecutorConfig {
    fn default() -> Self {
        Self {
            invocation_timeout: DEFAULT_INVOCATION_TIMEOUT,
            max_component_bytes: DEFAULT_MAX_COMPONENT_BYTES,
            max_memory_bytes: DEFAULT_MAX_MEMORY_BYTES,
            max_fuel: DEFAULT_MAX_FUEL,
        }
    }
}

pub(crate) struct ExecutionState {
    pub(crate) runtime: Option<Arc<dyn CanopyPluginRuntime>>,
    pub(crate) table: ResourceTable,
    pub(crate) clocks: WasiClocksCtx,
    pub(crate) random: WasiRandomCtx,
    limits: StoreLimits,
}

/// Wasmtime-backed [`PluginExecutor`] for executing WASM server plugin components.
pub struct WasmtimePluginExecutor {
    data: Arc<dyn PluginCache>,
    engine: Engine,
    linker: CanopyWasmLinker,
    config: WasmtimeExecutorConfig,
}

impl WasmtimePluginExecutor {
    pub fn new(
        data: Arc<dyn PluginCache>,
        config: WasmtimeExecutorConfig,
    ) -> Result<Self, WasmtimeExecutorError> {
        let mut wasmtime_config = Config::new();

        wasmtime_config
            .cache(Some(Cache::from_file(None)?))
            .wasm_component_model(true)
            .wasm_component_model_async(true)
            .concurrency_support(true)
            .parallel_compilation(true)
            .cranelift_opt_level(OptLevel::Speed)
            .compiler_inlining(Inlining::Yes)
            .strategy(wasmtime::Strategy::Cranelift)
            .consume_fuel(true);

        let engine = Engine::new(&wasmtime_config)?;
        let linker = CanopyWasmLinker::new(&engine)?;

        Ok(Self {
            data,
            engine,
            linker,
            config,
        })
    }

    async fn load_component(
        &self,
        identity: &PluginIdentity,
    ) -> Result<Component, WasmtimeExecutorError> {
        let data = self
            .data
            .open(identity, &PluginFilePath::server_module())
            .await?
            .ok_or(WasmtimeExecutorError::MissingServerModule)?;

        let mut data_buffer = Vec::new();
        let max_component = self.config.max_component_bytes;

        data.take(max_component + 1)
            .read_to_end(&mut data_buffer)
            .await?;

        if data_buffer.len() as u64 > max_component {
            return Err(WasmtimeExecutorError::PluginFault(anyhow::anyhow!(
                "server component exceeds {max_component} bytes"
            )));
        }

        let engine = self.engine.clone();

        tokio::task::spawn_blocking(move || Component::from_binary(&engine, &data_buffer))
            .await?
            .map_err(WasmtimeExecutorError::plugin)
    }

    fn create_store(
        &self,
        runtime: Option<Arc<dyn CanopyPluginRuntime>>,
    ) -> Result<Store<ExecutionState>, WasmtimeExecutorError> {
        let state = ExecutionState {
            runtime,
            table: ResourceTable::new(),
            clocks: WasiClocksCtx::default(),
            random: WasiRandomCtx::default(),
            limits: StoreLimitsBuilder::new()
                .memory_size(self.config.max_memory_bytes)
                .table_elements(10_000)
                .instances(16)
                .memories(4)
                .tables(4)
                .trap_on_grow_failure(true)
                .build(),
        };

        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store.set_fuel(self.config.max_fuel)?;
        store.fuel_async_yield_interval(Some(10_000))?;

        Ok(store)
    }

    async fn describe_component(
        &self,
        identity: &PluginIdentity,
    ) -> Result<PluginData<PluginApiManifest>, WasmtimeExecutorError> {
        let component = self.load_component(identity).await?;
        let mut store = self.create_store(None)?;

        let raw_manifest = tokio::time::timeout(self.config.invocation_timeout, async {
            let plugin = self.linker.instantiate(&mut store, &component).await?;

            plugin
                .canopy_server_plugin_server_plugin_runtime()
                .call_describe(&mut store)
                .await
        })
        .await?
        .map_err(WasmtimeExecutorError::plugin)?
        .map_err(|message| WasmtimeExecutorError::PluginFault(anyhow::anyhow!(message)))?;

        let raw_bytes = raw_manifest.len();
        let manifest = serde_json::from_str(&raw_manifest)?;

        Ok(PluginData::new(manifest, raw_bytes))
    }

    async fn invoke_component(
        &self,
        invocation: PluginInvocation,
        runtime: Arc<dyn CanopyPluginRuntime>,
    ) -> Result<InvocationOutput, WasmtimeExecutorError> {
        let component = self.load_component(&invocation.instance.identity).await?;

        let context = RequestContext {
            tenant_id: invocation.tenant_id.to_string(),
            user_id: invocation.user_id.to_string(),
            instance_id: invocation.instance.id.to_string(),
            config: serde_json::Value::Object(invocation.instance.config).to_string(),
        };

        let mut store = self.create_store(Some(runtime))?;

        let result = tokio::time::timeout(self.config.invocation_timeout, async {
            let plugin = self.linker.instantiate(&mut store, &component).await?;

            store
                .run_concurrent(async |accessor| {
                    plugin
                        .canopy_server_plugin_server_plugin_runtime()
                        .call_invoke(accessor, context, invocation.function, invocation.args)
                        .await
                })
                .await?
        })
        .await?
        .map_err(WasmtimeExecutorError::plugin)?;

        match result {
            Ok(response) => {
                let data_bytes = response.data.len();
                let data = serde_json::from_str(&response.data)?;

                let event_bytes = response.events.iter().fold(0usize, |total, event| {
                    total.saturating_add(event.payload.len())
                });

                let events = response
                    .events
                    .into_iter()
                    .map(EmittedPluginEvent::try_from)
                    .collect::<Result<Vec<_>, _>>()?;

                Ok(InvocationOutput {
                    data: PluginData::new(data, data_bytes),
                    events: PluginData::new(events, event_bytes),
                })
            }
            Err(PluginError::Status(status)) => {
                let code = RpcCode::try_from(status.code)
                    .ok()
                    .filter(|code| *code != RpcCode::Ok)
                    .ok_or_else(|| {
                        WasmtimeExecutorError::PluginFault(anyhow::anyhow!(
                            "plugin returned invalid RPC status code: {}",
                            status.code
                        ))
                    })?;

                let raw_bytes = status.details.as_ref().map_or(0, String::len);
                let details = status
                    .details
                    .as_deref()
                    .map(serde_json::from_str)
                    .transpose()?;

                Err(WasmtimeExecutorError::PluginError(PluginData::new(
                    PluginStatus {
                        code,
                        message: status.message,
                        details,
                    },
                    raw_bytes,
                )))
            }
            Err(PluginError::RuntimeError(message)) => {
                Err(WasmtimeExecutorError::PluginFault(anyhow::anyhow!(message)))
            }
        }
    }
}

#[async_trait]
impl PluginExecutor for WasmtimePluginExecutor {
    async fn describe(
        &self,
        identity: &PluginIdentity,
    ) -> Result<PluginData<PluginApiManifest>, PluginExecutorError> {
        Ok(self.describe_component(identity).await?)
    }

    async fn invoke(
        &self,
        invocation: PluginInvocation,
        runtime: Arc<dyn CanopyPluginRuntime>,
    ) -> Result<InvocationOutput, PluginExecutorError> {
        Ok(self.invoke_component(invocation, runtime).await?)
    }
}

impl TryFrom<PluginEvent> for EmittedPluginEvent {
    type Error = WasmtimeExecutorError;

    fn try_from(event: PluginEvent) -> Result<Self, Self::Error> {
        let payload = serde_json::from_str(&event.payload)?;
        let access = PluginPolicy::try_from(event.access)?;

        Ok(Self {
            name: event.name,
            payload,
            access,
        })
    }
}
