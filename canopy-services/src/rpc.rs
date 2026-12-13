use std::{sync::Arc, time::Duration};

use canopy_plugin_cache::{
    PluginCache, PluginCacheError, PluginFilePath, PluginName, PluginVersion,
};
use canopy_protocol::rpc::{PluginStatus, RpcCode, RpcRequest};
use canopy_server_event_bus::{Event, EventBus, EventBusMessage, EventSource};
use canopy_server_repositories::{
    plugin::{
        AccessScope, PluginInstance, PluginPolicy, PluginRepository, PluginRepositoryError,
        PluginRepositoryTransaction,
    },
    tenant::TenantId,
    users::UserId,
};

use crate::authz::{AccessRequirement, AuthorizationError, AuthorizationService};
use tokio::{
    io::AsyncReadExt,
    sync::{Mutex, Semaphore},
};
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

pub use canopy_server_repositories::plugin::PluginInstanceId;

#[derive(Debug, serde::Deserialize, serde::Serialize)]
pub struct PublicPluginInstance {
    pub instance_id: PluginInstanceId,
    pub name: PluginName,
    pub version: PluginVersion,
}

impl From<PluginInstance> for PublicPluginInstance {
    fn from(value: PluginInstance) -> Self {
        Self {
            instance_id: value.id,
            name: value.identity.name,
            version: value.identity.version,
        }
    }
}

mod runtime;

wasmtime::component::bindgen!({
    path: "../canopy-plugin/wit/canopy-server-plugin.wit",
    world: "canopy-server-plugin",
    imports: { default: trappable },
    exports: { default: async },
});

use exports::canopy::server_plugin::server_plugin_runtime::{
    PluginError, PluginEvent, RequestContext,
};

const MAX_COMPONENT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
const MAX_EVENTS_PER_INVOCATION: usize = 64;
const MAX_EVENT_NAME_BYTES: usize = 128;

#[derive(Debug, thiserror::Error)]
pub enum PluginServiceError {
    #[error("plugin instance not found")]
    PluginInstanceNotFound,
    #[error("plugin does not contain server module")]
    MissingServerModule,
    #[error(transparent)]
    PluginError(#[from] PluginStatus),
    #[error("internal engine error: {0}")]
    InternalEngineError(anyhow::Error),
    #[error("plugin runtime error: {0}")]
    PluginRuntimeError(anyhow::Error),
    #[error("plugin execution capacity is exhausted")]
    Busy,
    #[error("plugin execution timed out")]
    Timeout,
}

impl From<PluginRepositoryError> for PluginServiceError {
    fn from(value: PluginRepositoryError) -> Self {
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
    instance_id: PluginInstanceId,
    transaction: Arc<Mutex<Box<dyn PluginRepositoryTransaction>>>,
    table: ResourceTable,
    clocks: WasiClocksCtx,
    random: WasiRandomCtx,
    limits: StoreLimits,
}

fn create_linker(engine: &Engine) -> wasmtime::Result<Linker<ExecutionState>> {
    let mut linker: Linker<ExecutionState> = Linker::new(engine);

    canopy::server_plugin::plugin_runtime_service::add_to_linker::<
        _,
        wasmtime::component::HasSelf<_>,
    >(&mut linker, |state| state)?;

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
    plugins: Arc<dyn PluginRepository>,
    authorization: Arc<AuthorizationService>,
    data: Arc<dyn PluginCache>,
    events: Arc<dyn EventBus>,
    engine: Engine,
    linker: Linker<ExecutionState>,
    permits: Semaphore,
}

impl PluginService {
    pub fn new(
        plugins: Arc<dyn PluginRepository>,
        authorization: Arc<AuthorizationService>,
        data: Arc<dyn PluginCache>,
        events: Arc<dyn EventBus>,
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
            plugins,
            authorization,
            data,
            events,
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
    ) -> Result<serde_json::Value, PluginServiceError> {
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

        match self
            .authorization
            .authorize(
                tenant_id,
                user_id,
                &AccessRequirement::PluginInstance(instance_id),
            )
            .await
        {
            Ok(()) => {}
            Err(AuthorizationError::Forbidden) => {
                return Err(PluginServiceError::PluginInstanceNotFound);
            }
            Err(AuthorizationError::Internal(error)) => {
                return Err(PluginServiceError::InternalEngineError(error));
            }
        }

        let instance = self
            .plugins
            .get_instance(tenant_id, instance_id)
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

        let mut transaction = self.plugins.begin_transaction(tenant_id, user_id).await?;

        let path = transaction
            .access(instance_id, AccessScope::Ancestors)
            .await?;

        if AuthorizationService::evaluate_access(&path, AccessScope::Ancestors).is_err() {
            return Err(PluginServiceError::PluginInstanceNotFound);
        }

        let context = RequestContext {
            tenant_id: tenant_id.to_string(),
            user_id: user_id.to_string(),
            instance_id: instance.id.to_string(),
            config: serde_json::Value::Object(instance.config).to_string(),
        };

        let state = ExecutionState {
            instance_id: instance.id,
            transaction: Arc::new(Mutex::new(transaction)),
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

        let invocation = async {
            store.set_fuel(10_000_000)?;
            store.fuel_async_yield_interval(Some(10_000))?;

            let result = tokio::time::timeout(Duration::from_secs(5), async {
                let plugin =
                    CanopyServerPlugin::instantiate_async(&mut store, &component, &self.linker)
                        .await?;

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

            match result {
                Ok(response) => {
                    if response.data.len() > MAX_PAYLOAD_BYTES {
                        return Err(PluginServiceError::PluginRuntimeError(anyhow::anyhow!(
                            "plugin response exceeds 1 MiB"
                        )));
                    }

                    let data = serde_json::from_str(&response.data)
                        .map_err(|error| PluginServiceError::PluginRuntimeError(error.into()))?;

                    let events = parse_plugin_events(instance.id, response.events)?;

                    Ok((data, events))
                }
                Err(PluginError::Status(status)) => {
                    let code = RpcCode::try_from(status.code)
                        .ok()
                        .filter(|code| *code != RpcCode::Ok)
                        .ok_or_else(|| {
                            PluginServiceError::PluginRuntimeError(anyhow::anyhow!(
                                "plugin returned invalid RPC status code: {}",
                                status.code
                            ))
                        })?;

                    let details = match status.details {
                        Some(raw) => {
                            if raw.len() > MAX_PAYLOAD_BYTES {
                                return Err(PluginServiceError::PluginRuntimeError(
                                    anyhow::anyhow!("plugin error details exceed 1 MiB"),
                                ));
                            }

                            Some(serde_json::from_str(&raw).map_err(|error| {
                                PluginServiceError::PluginRuntimeError(error.into())
                            })?)
                        }
                        None => None,
                    };

                    Err(PluginServiceError::PluginError(PluginStatus {
                        code,
                        message: status.message,
                        details,
                    }))
                }
                Err(PluginError::RuntimeError(message)) => Err(
                    PluginServiceError::PluginRuntimeError(anyhow::anyhow!(message)),
                ),
            }
        }
        .await;

        let state = store.into_data();

        let transaction = Arc::into_inner(state.transaction).ok_or_else(|| {
            PluginServiceError::InternalEngineError(anyhow::anyhow!(
                "plugin transaction still referenced after invocation completed"
            ))
        })?;

        let mut transaction = transaction.into_inner();

        match invocation {
            Ok((data, mut events)) => {
                if events
                    .iter()
                    .any(|published| published.access == PluginPolicy::Inherited)
                {
                    let instance_policy = match transaction.effective_policy(instance.id).await {
                        Ok(policy) => policy,
                        Err(error) => {
                            if let Err(rollback_error) = transaction.rollback().await {
                                tracing::warn!(%rollback_error, "failed to roll back plugin transaction");
                            }

                            return Err(error.into());
                        }
                    };

                    for published in &mut events {
                        if published.access == PluginPolicy::Inherited {
                            published.access = instance_policy.clone();
                        }
                    }
                }

                transaction.commit().await?;

                self.announce(tenant_id, events).await;

                Ok(data)
            }
            Err(error) => {
                if let Err(rollback_error) = transaction.rollback().await {
                    tracing::warn!(%rollback_error, "failed to roll back plugin transaction");
                }

                Err(error)
            }
        }
    }

    /// Publishes events returned by a successful invocation.
    async fn announce(&self, tenant_id: TenantId, events: Vec<EventBusMessage>) {
        for published in events {
            let source = published.event.source;

            if let Err(error) = self.events.publish(tenant_id, published).await {
                tracing::warn!(tenant_id = %tenant_id, ?source, %error, "plugin event was not published");
            }
        }
    }
}

fn parse_plugin_events(
    instance_id: PluginInstanceId,
    raw_events: Vec<PluginEvent>,
) -> Result<Vec<EventBusMessage>, PluginServiceError> {
    if raw_events.len() > MAX_EVENTS_PER_INVOCATION {
        return Err(PluginServiceError::PluginRuntimeError(anyhow::anyhow!(
            "plugin emitted more than {MAX_EVENTS_PER_INVOCATION} events"
        )));
    }

    let source = EventSource::PluginInstance { instance_id };
    let mut total_payload_bytes = 0usize;
    let mut events = Vec::with_capacity(raw_events.len());

    for event in raw_events {
        if event.name.is_empty() || event.name.len() > MAX_EVENT_NAME_BYTES {
            return Err(PluginServiceError::PluginRuntimeError(anyhow::anyhow!(
                "plugin event name must be between 1 and {MAX_EVENT_NAME_BYTES} bytes"
            )));
        }

        total_payload_bytes = total_payload_bytes.saturating_add(event.payload.len());

        if total_payload_bytes > MAX_PAYLOAD_BYTES {
            return Err(PluginServiceError::PluginRuntimeError(anyhow::anyhow!(
                "plugin event payloads exceed 1 MiB"
            )));
        }

        let payload = serde_json::from_str(&event.payload).map_err(|error| {
            PluginServiceError::PluginRuntimeError(anyhow::anyhow!(
                "plugin event payload is not valid JSON: {error}"
            ))
        })?;

        let access = PluginPolicy::try_from(event.access).map_err(|error| {
            PluginServiceError::PluginRuntimeError(anyhow::anyhow!(
                "plugin event access policy is invalid: {error:?}"
            ))
        })?;

        events.push(EventBusMessage {
            event: Event {
                name: event.name,
                source,
                payload,
            },
            access,
        });
    }

    Ok(events)
}

#[cfg(test)]
mod tests;
