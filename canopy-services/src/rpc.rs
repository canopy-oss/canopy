use std::{sync::Arc, time::Duration};

use canopy_plugin_cache::{
    PluginCache, PluginCacheError, PluginFilePath, PluginName, PluginVersion,
};
use canopy_rpc::{RpcRequest, RpcResponse};
use canopy_server_repositories::{
    object_store::ObjectRepository,
    plugin_instance::{PluginInstance, PluginInstanceRepository, PluginInstanceRepositoryError},
    tenant::TenantId,
    users::UserId,
};
use tokio::{io::AsyncReadExt, sync::Semaphore};
use wasmtime::{
    Cache, Inlining, OptLevel,
    component::{Component, Linker, ResourceTable},
};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};
use wasmtime_wasi::{
    clocks::{WasiClocks, WasiClocksCtx, WasiClocksCtxView},
    p2::bindings::{clocks, random},
    random::{WasiRandom, WasiRandomCtx},
};

pub use canopy_server_repositories::plugin_instance::PluginInstanceId;

pub use canopy_server_repositories::object_store::Key;

#[derive(Debug, serde::Deserialize, serde::Serialize)]
pub struct PublicPluginInstance {
    pub instance_id: PluginInstanceId,
    pub name: PluginName,
    pub version: PluginVersion,
}

impl From<PluginInstance> for PublicPluginInstance {
    fn from(value: canopy_server_repositories::plugin_instance::PluginInstance) -> Self {
        Self {
            instance_id: value.id,
            name: value.identity.name,
            version: value.identity.version,
        }
    }
}

mod storage;

wasmtime::component::bindgen!({
    path: "../canopy-plugin/wit/canopy-server-plugin.wit",
    world: "canopy-server-plugin",
    imports: { default: trappable },
    exports: { default: async },
    with: { "canopy:server-plugin/storage.key": Key },
});

use exports::canopy::server_plugin::server_plugin_runtime::{PluginError, RequestContext};

const MAX_COMPONENT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum PluginServiceError {
    #[error("plugin instance not found")]
    PluginInstanceNotFound,
    #[error("plugin does not contain server module")]
    MissingServerModule,
    #[error("internal engine error: {0}")]
    InternalEngineError(anyhow::Error),
    #[error("plugin runtime error: {0}")]
    PluginRuntimeError(anyhow::Error),
    #[error("plugin execution capacity is exhausted")]
    Busy,
    #[error("plugin execution timed out")]
    Timeout,
}

impl From<PluginInstanceRepositoryError> for PluginServiceError {
    fn from(value: PluginInstanceRepositoryError) -> Self {
        Self::InternalEngineError(value.into())
    }
}

impl From<PluginCacheError> for PluginServiceError {
    fn from(value: PluginCacheError) -> Self {
        Self::InternalEngineError(value.into())
    }
}

impl From<std::io::Error> for PluginServiceError {
    fn from(value: std::io::Error) -> Self {
        Self::InternalEngineError(value.into())
    }
}

impl From<wasmtime::Error> for PluginServiceError {
    fn from(value: wasmtime::Error) -> Self {
        Self::PluginRuntimeError(value.into())
    }
}

struct ExecutionState {
    tenant_id: String,
    instance_id: String,
    objects: Arc<dyn ObjectRepository + Send + Sync>,
    table: ResourceTable,
    clocks: WasiClocksCtx,
    random: WasiRandomCtx,
    limits: StoreLimits,
}

fn create_linker(engine: &Engine) -> wasmtime::Result<Linker<ExecutionState>> {
    let mut linker: Linker<ExecutionState> = Linker::new(engine);

    canopy::server_plugin::storage::add_to_linker::<_, wasmtime::component::HasSelf<_>>(
        &mut linker,
        |state| state,
    )?;

    clocks::wall_clock::add_to_linker::<_, WasiClocks>(&mut linker, |state| WasiClocksCtxView {
        ctx: &mut state.clocks,
        table: &mut state.table,
    })?;

    clocks::monotonic_clock::add_to_linker::<_, WasiClocks>(&mut linker, |state| {
        WasiClocksCtxView {
            ctx: &mut state.clocks,
            table: &mut state.table,
        }
    })?;

    random::random::add_to_linker::<_, WasiRandom>(&mut linker, |state| &mut state.random)?;
    random::insecure::add_to_linker::<_, WasiRandom>(&mut linker, |state| &mut state.random)?;
    random::insecure_seed::add_to_linker::<_, WasiRandom>(&mut linker, |state| &mut state.random)?;

    Ok(linker)
}

pub struct PluginService {
    instances: Arc<dyn PluginInstanceRepository>,
    data: Arc<dyn PluginCache>,
    objects: Arc<dyn ObjectRepository + Send + Sync>,
    engine: Engine,
    linker: Linker<ExecutionState>,
    permits: Semaphore,
}

impl PluginService {
    pub fn new(
        instances: Arc<dyn PluginInstanceRepository>,
        data: Arc<dyn PluginCache>,
        objects: Arc<dyn ObjectRepository + Send + Sync>,
    ) -> Result<Self, PluginServiceError> {
        let mut config = Config::new();

        config
            .cache(Some(Cache::from_file(None)?))
            .wasm_component_model(true)
            .wasm_component_model_async(true)
            .concurrency_support(true)
            .parallel_compilation(true)
            .cranelift_opt_level(OptLevel::Speed)
            .compiler_inlining(Inlining::Yes)
            .strategy(wasmtime::Strategy::Cranelift)
            .consume_fuel(true);

        let engine = Engine::new(&config)?;
        let linker = create_linker(&engine)?;

        Ok(Self {
            instances,
            data,
            objects,
            engine,
            linker,
            permits: Semaphore::new(16),
        })
    }

    pub async fn execute_rpc(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        instance_id: PluginInstanceId,
        request: RpcRequest,
    ) -> Result<RpcResponse, PluginServiceError> {
        let args = request.data.to_string();

        if args.len() > MAX_PAYLOAD_BYTES {
            return Err(PluginServiceError::PluginRuntimeError(anyhow::anyhow!(
                "RPC payload exceeds 1 MiB"
            )));
        }

        let _permit = self
            .permits
            .try_acquire()
            .map_err(|_| PluginServiceError::Busy)?;

        let instance = self
            .instances
            .get(tenant_id, instance_id)
            .await?
            .ok_or(PluginServiceError::PluginInstanceNotFound)?;

        let data = self
            .data
            .open(&instance.identity, &PluginFilePath::server_module())
            .await?
            .ok_or(PluginServiceError::MissingServerModule)?;

        let mut data_buffer = Vec::new();

        data.take(MAX_COMPONENT_BYTES + 1)
            .read_to_end(&mut data_buffer)
            .await?;

        if data_buffer.len() as u64 > MAX_COMPONENT_BYTES {
            return Err(PluginServiceError::PluginRuntimeError(anyhow::anyhow!(
                "server component exceeds 64 MiB"
            )));
        }

        let engine = self.engine.clone();

        let component =
            tokio::task::spawn_blocking(move || Component::from_binary(&engine, &data_buffer))
                .await
                .map_err(|error| PluginServiceError::InternalEngineError(error.into()))??;

        let context = RequestContext {
            tenant_id: tenant_id.to_string(),
            user_id: user_id.to_string(),
            instance_id: instance.id.to_string(),
        };

        let state = ExecutionState {
            tenant_id: context.tenant_id.clone(),
            instance_id: context.instance_id.clone(),
            objects: self.objects.clone(),
            table: ResourceTable::new(),
            clocks: WasiClocksCtx::default(),
            random: WasiRandomCtx::default(),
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
        store.set_fuel(10_000_000)?;
        store.fuel_async_yield_interval(Some(10_000))?;

        let result = tokio::time::timeout(Duration::from_secs(5), async {
            let plugin =
                CanopyServerPlugin::instantiate_async(&mut store, &component, &self.linker).await?;

            store
                .run_concurrent(async |accessor| {
                    plugin
                        .canopy_server_plugin_server_plugin_runtime()
                        .call_invoke(accessor, context, request.function, args)
                        .await
                })
                .await?
        })
        .await
        .map_err(|_| PluginServiceError::Timeout)??;

        let (code, data) = match result {
            Ok(output) => {
                if output.len() > MAX_PAYLOAD_BYTES {
                    return Err(PluginServiceError::PluginRuntimeError(anyhow::anyhow!(
                        "plugin response exceeds 1 MiB"
                    )));
                }

                let data = serde_json::from_str(&output)
                    .map_err(|error| PluginServiceError::PluginRuntimeError(error.into()))?;

                (200, data)
            }
            Err(error) => {
                let (code, message) = match error {
                    PluginError::InvalidName(name) => (404, name),
                    PluginError::IncompatibleArgs(message) => (400, message),
                    PluginError::RuntimeError(message) => (500, message),
                };

                (code, serde_json::json!({ "error": message }))
            }
        };

        Ok(RpcResponse {
            request_id: request.request_id,
            code: Some(code),
            data,
        })
    }
}

#[cfg(test)]
mod tests;
