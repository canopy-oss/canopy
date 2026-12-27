//! QuickJS-backed [`PluginExecutor`] adapter for executing JavaScript server plugin modules.

use std::{
    num::NonZeroUsize,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use async_trait::async_trait;
use canopy_protocol::{
    PluginApiManifest, PluginDigest, PluginFilePath,
    rpc::{PluginStatus, RpcCode},
};
use canopy_services::{
    plugins::PluginDataCache,
    rpc::{
        CanopyPluginRuntime, EmittedPluginEvent, InvocationOutput, PluginData, PluginDescriber,
        PluginExecutor, PluginExecutorError, PluginInvocation,
    },
};
use moka::future::Cache as MokaCache;
use rquickjs::{
    AsyncContext, AsyncRuntime, CatchResultExt, CaughtError, Ctx, Function, Module, Object,
    Promise, Value, function::This, module::Evaluated,
};
use tokio::io::AsyncReadExt;
use tracing::Instrument;

mod error;
mod runtime;

pub use error::QuickJsExecutorError;

const DEFAULT_INVOCATION_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_MAX_MODULE_BYTES: u64 = 16 * 1024 * 1024;
const DEFAULT_MAX_MEMORY_BYTES: usize = 64 * 1024 * 1024;
const DEFAULT_MAX_STACK_BYTES: usize = 1024 * 1024;
const DEFAULT_MANIFEST_CACHE_CAPACITY: NonZeroUsize = NonZeroUsize::new(256).unwrap();

/// Execution limits and manifest cache settings for [`QuickJsPluginExecutor`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct QuickJsExecutorConfig {
    #[serde(with = "humantime_serde")]
    pub invocation_timeout: Duration,
    pub max_module_bytes: u64,
    pub max_memory_bytes: usize,
    pub max_stack_bytes: usize,
    pub manifest_cache_capacity: Option<NonZeroUsize>,
}

impl Default for QuickJsExecutorConfig {
    fn default() -> Self {
        Self {
            invocation_timeout: DEFAULT_INVOCATION_TIMEOUT,
            max_module_bytes: DEFAULT_MAX_MODULE_BYTES,
            max_memory_bytes: DEFAULT_MAX_MEMORY_BYTES,
            max_stack_bytes: DEFAULT_MAX_STACK_BYTES,
            manifest_cache_capacity: Some(DEFAULT_MANIFEST_CACHE_CAPACITY),
        }
    }
}

/// QuickJS-backed [`PluginExecutor`] and [`PluginDescriber`] for JavaScript server plugin modules.
pub struct QuickJsPluginExecutor {
    data: Arc<dyn PluginDataCache>,
    manifests: Option<MokaCache<PluginDigest, PluginData<Arc<PluginApiManifest>>>>,
    config: QuickJsExecutorConfig,
}

impl QuickJsPluginExecutor {
    pub fn new(data: Arc<dyn PluginDataCache>, config: QuickJsExecutorConfig) -> Self {
        let manifests = config
            .manifest_cache_capacity
            .map(|capacity| MokaCache::new(capacity.get() as u64));

        Self {
            data,
            manifests,
            config,
        }
    }

    async fn load_module(&self, digest: &PluginDigest) -> Result<String, QuickJsExecutorError> {
        let data = self
            .data
            .open(digest, &PluginFilePath::server_module())
            .await?
            .ok_or(QuickJsExecutorError::MissingServerModule)?;

        let mut buffer = Vec::new();
        let max_bytes = self.config.max_module_bytes;

        data.take(max_bytes + 1).read_to_end(&mut buffer).await?;

        if buffer.len() as u64 > max_bytes {
            return Err(QuickJsExecutorError::PluginFault(anyhow::anyhow!(
                "server module exceeds {max_bytes} bytes"
            )));
        }

        String::from_utf8(buffer).map_err(QuickJsExecutorError::plugin)
    }

    async fn describe_source_string(
        &self,
        source: String,
    ) -> Result<PluginData<PluginApiManifest>, QuickJsExecutorError> {
        let config = self.config.clone();
        let timed_out = Arc::new(AtomicBool::new(false));
        let flag = timed_out.clone();
        let span = tracing::Span::current();
        let started = Instant::now();

        let handle = tokio::task::spawn_blocking(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| QuickJsExecutorError::Internal(error.into()))?;

            let local = tokio::task::LocalSet::new();

            rt.block_on(local.run_until(run_describe(source, config, flag).instrument(span)))
        });

        match tokio::time::timeout(self.config.invocation_timeout, handle).await {
            Ok(joined) => {
                let result =
                    joined.map_err(|error| QuickJsExecutorError::Internal(error.into()))?;

                tracing::debug!(
                    duration_ms = started.elapsed().as_millis() as u64,
                    "QuickJS plugin describe finished"
                );

                result
            }
            Err(_) => {
                timed_out.store(true, Ordering::Relaxed);

                tracing::warn!(
                    timeout_ms = self.config.invocation_timeout.as_millis() as u64,
                    "QuickJS plugin describe timed out"
                );

                Err(QuickJsExecutorError::Timeout)
            }
        }
    }

    #[tracing::instrument(skip_all, level = "debug", fields(%digest))]
    async fn describe_module(
        &self,
        digest: &PluginDigest,
    ) -> Result<PluginData<PluginApiManifest>, QuickJsExecutorError> {
        let source = self.load_module(digest).await?;

        self.describe_source_string(source).await
    }

    #[tracing::instrument(
        skip_all,
        fields(
            digest = %invocation.digest,
            function = %invocation.function,
        )
    )]
    async fn invoke_module(
        &self,
        invocation: PluginInvocation,
        plugin_runtime: Arc<dyn CanopyPluginRuntime>,
    ) -> Result<InvocationOutput, QuickJsExecutorError> {
        let source = self.load_module(&invocation.digest).await?;
        let config = self.config.clone();
        let timed_out = Arc::new(AtomicBool::new(false));
        let flag = timed_out.clone();
        let span = tracing::Span::current();
        let started = Instant::now();

        let handle = tokio::task::spawn_blocking(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| QuickJsExecutorError::Internal(error.into()))?;

            let local = tokio::task::LocalSet::new();

            rt.block_on(local.run_until(
                run_invoke(source, invocation, plugin_runtime, config, flag).instrument(span),
            ))
        });

        match tokio::time::timeout(self.config.invocation_timeout, handle).await {
            Ok(joined) => {
                let result =
                    joined.map_err(|error| QuickJsExecutorError::Internal(error.into()))?;

                tracing::debug!(
                    duration_ms = started.elapsed().as_millis() as u64,
                    "QuickJS plugin invocation finished"
                );

                result
            }
            Err(_) => {
                timed_out.store(true, Ordering::Relaxed);

                tracing::warn!(
                    timeout_ms = self.config.invocation_timeout.as_millis() as u64,
                    "QuickJS plugin invocation timed out"
                );

                Err(QuickJsExecutorError::Timeout)
            }
        }
    }
}

async fn create_js_context(
    config: &QuickJsExecutorConfig,
    timed_out: Arc<AtomicBool>,
) -> Result<(AsyncRuntime, AsyncContext), QuickJsExecutorError> {
    let rt = AsyncRuntime::new()
        .map_err(|error| QuickJsExecutorError::Internal(anyhow::anyhow!("{error}")))?;

    rt.set_memory_limit(config.max_memory_bytes).await;
    rt.set_max_stack_size(config.max_stack_bytes).await;
    rt.set_interrupt_handler(Some(Box::new(move || timed_out.load(Ordering::Relaxed))))
        .await;
    rt.set_loader(quickjs_jit_stdlib::resolver(), quickjs_jit_stdlib::loader())
        .await;

    let ctx = AsyncContext::full(&rt)
        .await
        .map_err(|error| QuickJsExecutorError::Internal(anyhow::anyhow!("{error}")))?;

    ctx.async_with(async |ctx| {
        quickjs_jit_stdlib::init(&ctx)
            .catch(&ctx)
            .map_err(|err| map_caught_error(&ctx, err))
    })
    .await?;

    Ok((rt, ctx))
}

async fn run_describe(
    source: String,
    config: QuickJsExecutorConfig,
    timed_out: Arc<AtomicBool>,
) -> Result<PluginData<PluginApiManifest>, QuickJsExecutorError> {
    let (_rt, ctx) = create_js_context(&config, timed_out).await?;

    ctx.async_with(async |ctx| {
        let (module, promise) = Module::declare(ctx.clone(), "server.js", source)
            .catch(&ctx)
            .map_err(|err| map_caught_error(&ctx, err))?
            .eval()
            .catch(&ctx)
            .map_err(|err| map_caught_error(&ctx, err))?;

        promise
            .into_future::<()>()
            .await
            .catch(&ctx)
            .map_err(|err| map_caught_error(&ctx, err))?;

        let (receiver, describe) = resolve_module_method(&ctx, &module, "describe")?;

        let result: Value = match receiver {
            Some(this) => describe.call((This(this),)),
            None => describe.call(()),
        }
        .catch(&ctx)
        .map_err(|err| map_caught_error(&ctx, err))?;

        let resolved = resolve_maybe_promise(&ctx, result).await?;

        let raw_manifest = if let Some(text) = resolved.as_string() {
            text.to_string()
                .map_err(|err| QuickJsExecutorError::plugin(anyhow::anyhow!("{err}")))?
        } else {
            let json = runtime::value_to_json(&ctx, resolved)
                .catch(&ctx)
                .map_err(|err| map_caught_error(&ctx, err))?;

            serde_json::to_string(&json)?
        };

        let raw_bytes = raw_manifest.len();
        let manifest: PluginApiManifest = serde_json::from_str(&raw_manifest)?;

        Ok(PluginData::new(manifest, raw_bytes))
    })
    .await
}

async fn run_invoke(
    source: String,
    invocation: PluginInvocation,
    plugin_runtime: Arc<dyn CanopyPluginRuntime>,
    config: QuickJsExecutorConfig,
    timed_out: Arc<AtomicBool>,
) -> Result<InvocationOutput, QuickJsExecutorError> {
    let (_rt, ctx) = create_js_context(&config, timed_out).await?;
    let events: Arc<Mutex<Vec<EmittedPluginEvent>>> = Arc::new(Mutex::new(Vec::new()));

    let tenant_id = invocation.tenant_id.to_string();
    let user_id = invocation.user_id.to_string();
    let instance_id = invocation.instance.id.to_string();
    let config_json = serde_json::Value::Object(invocation.instance.config);
    let function_name = invocation.function;
    let args_raw = invocation.args;
    let events_handle = events.clone();

    let data: PluginData<serde_json::Value> = ctx
        .async_with(async |ctx| {
            let (module, promise) = Module::declare(ctx.clone(), "server.js", source)
                .catch(&ctx)
                .map_err(|err| map_caught_error(&ctx, err))?
                .eval()
                .catch(&ctx)
                .map_err(|err| map_caught_error(&ctx, err))?;

            promise
                .into_future::<()>()
                .await
                .catch(&ctx)
                .map_err(|err| map_caught_error(&ctx, err))?;

            let (receiver, invoke) = resolve_module_method(&ctx, &module, "invoke")?;

            let js_ctx = Object::new(ctx.clone())
                .catch(&ctx)
                .map_err(|err| map_caught_error(&ctx, err))?;

            js_ctx
                .set("tenantId", tenant_id)
                .catch(&ctx)
                .map_err(|err| map_caught_error(&ctx, err))?;

            js_ctx
                .set("userId", user_id)
                .catch(&ctx)
                .map_err(|err| map_caught_error(&ctx, err))?;

            js_ctx
                .set("instanceId", instance_id)
                .catch(&ctx)
                .map_err(|err| map_caught_error(&ctx, err))?;

            let js_config = runtime::json_to_value(&ctx, &config_json)
                .catch(&ctx)
                .map_err(|err| map_caught_error(&ctx, err))?;

            js_ctx
                .set("config", js_config)
                .catch(&ctx)
                .map_err(|err| map_caught_error(&ctx, err))?;

            let js_runtime = runtime::build_runtime_object(&ctx, plugin_runtime)
                .catch(&ctx)
                .map_err(|err| map_caught_error(&ctx, err))?;

            js_ctx
                .set("runtime", js_runtime)
                .catch(&ctx)
                .map_err(|err| map_caught_error(&ctx, err))?;

            let emit_event = runtime::build_emit_event(&ctx, events_handle)
                .catch(&ctx)
                .map_err(|err| map_caught_error(&ctx, err))?;

            js_ctx
                .set("emitEvent", emit_event)
                .catch(&ctx)
                .map_err(|err| map_caught_error(&ctx, err))?;

            let js_args: Value = ctx
                .json_parse(args_raw)
                .catch(&ctx)
                .map_err(|err| map_caught_error(&ctx, err))?;

            let result: Value = match receiver {
                Some(this) => invoke.call((This(this), js_ctx, function_name, js_args)),
                None => invoke.call((js_ctx, function_name, js_args)),
            }
            .catch(&ctx)
            .map_err(|err| map_caught_error(&ctx, err))?;

            let resolved = resolve_maybe_promise(&ctx, result).await?;

            let data = runtime::value_to_json(&ctx, resolved)
                .catch(&ctx)
                .map_err(|err| map_caught_error(&ctx, err))?;

            let raw_bytes = serde_json::to_string(&data)?.len();

            Ok::<_, QuickJsExecutorError>(PluginData::new(data, raw_bytes))
        })
        .await?;

    let collected_events: Vec<EmittedPluginEvent> = events
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .drain(..)
        .collect();

    let events_raw_bytes: usize = collected_events
        .iter()
        .map(|event| {
            event.name.len()
                + serde_json::to_string(&event.payload)
                    .map(|raw| raw.len())
                    .unwrap_or(0)
        })
        .sum();

    Ok(InvocationOutput {
        data,
        events: PluginData::new(collected_events, events_raw_bytes),
    })
}

fn resolve_module_method<'js>(
    ctx: &Ctx<'js>,
    module: &Module<'js, Evaluated>,
    name: &str,
) -> Result<(Option<Object<'js>>, Function<'js>), QuickJsExecutorError> {
    if let Ok(function) = module.get::<_, Function<'js>>(name) {
        return Ok((None, function));
    }

    let default_export: Object<'js> = module
        .get("default")
        .catch(ctx)
        .map_err(|err| map_caught_error(ctx, err))?;

    let function: Function<'js> = default_export
        .get(name)
        .catch(ctx)
        .map_err(|err| map_caught_error(ctx, err))?;

    Ok((Some(default_export), function))
}

async fn resolve_maybe_promise<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
) -> Result<Value<'js>, QuickJsExecutorError> {
    if value.is_promise() {
        let promise = Promise::from_value(value)
            .catch(ctx)
            .map_err(|err| map_caught_error(ctx, err))?;

        promise
            .into_future::<Value<'js>>()
            .await
            .catch(ctx)
            .map_err(|err| map_caught_error(ctx, err))
    } else {
        Ok(value)
    }
}

fn map_caught_error<'js>(ctx: &Ctx<'js>, error: CaughtError<'js>) -> QuickJsExecutorError {
    match error {
        CaughtError::Value(val) => extract_plugin_status(ctx, val)
            .unwrap_or_else(|message| QuickJsExecutorError::PluginFault(anyhow::anyhow!(message))),
        CaughtError::Exception(exception) => {
            if let Ok(status) = extract_plugin_status(ctx, exception.as_value().clone()) {
                return status;
            }

            let message = exception
                .message()
                .unwrap_or_else(|| "uncaught JS exception".to_owned());

            let stack = exception.stack().unwrap_or_default();

            if stack.is_empty() {
                QuickJsExecutorError::PluginFault(anyhow::anyhow!(message))
            } else {
                QuickJsExecutorError::PluginFault(anyhow::anyhow!("{message}\n{stack}"))
            }
        }
        CaughtError::Error(err) => QuickJsExecutorError::PluginFault(anyhow::anyhow!("{err}")),
    }
}

fn extract_plugin_status<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
) -> Result<QuickJsExecutorError, String> {
    let Some(obj) = value.as_object() else {
        return Err(format!("JS threw non-object value: {:?}", value.type_of()));
    };

    let code: Option<String> = obj.get("code").ok();
    let message: Option<String> = obj.get("message").ok();

    let (Some(code), Some(message)) = (code, message) else {
        return Err(format!(
            "uncaught JS error object: {}",
            runtime::value_to_json(ctx, value)
                .map(|v| v.to_string())
                .unwrap_or_else(|_| "<unserializable>".to_owned())
        ));
    };

    let Ok(rpc_code) = RpcCode::try_from(code.as_str()) else {
        return Err(format!("invalid RPC status code {code}: {message}"));
    };

    let details: Option<serde_json::Value> = obj
        .get::<_, Value>("details")
        .ok()
        .filter(|v| !v.is_undefined() && !v.is_null())
        .and_then(|v| runtime::value_to_json(ctx, v).ok());

    let raw_bytes = message.len()
        + details
            .as_ref()
            .and_then(|v| serde_json::to_string(v).ok())
            .map_or(0, |s| s.len());

    let status = PluginStatus {
        code: rpc_code,
        message,
        details,
    };

    Ok(QuickJsExecutorError::PluginError(PluginData::new(
        status, raw_bytes,
    )))
}

#[async_trait]
impl PluginDescriber for QuickJsPluginExecutor {
    async fn describe(
        &self,
        digest: &PluginDigest,
    ) -> Result<PluginData<Arc<PluginApiManifest>>, PluginExecutorError> {
        let Some(manifests) = &self.manifests else {
            let data = self.describe_module(digest).await?;

            return Ok(PluginData::new(Arc::new(data.value), data.raw_bytes));
        };

        manifests
            .try_get_with(digest.clone(), async {
                let data = self.describe_module(digest).await?;

                Ok::<_, QuickJsExecutorError>(PluginData::new(Arc::new(data.value), data.raw_bytes))
            })
            .await
            .map_err(|error| {
                Arc::try_unwrap(error)
                    .unwrap_or_else(|shared| QuickJsExecutorError::clone_shared(&shared))
                    .into()
            })
    }

    async fn describe_source(
        &self,
        script: &[u8],
    ) -> Result<PluginData<Arc<PluginApiManifest>>, PluginExecutorError> {
        let max_bytes = self.config.max_module_bytes;

        if script.len() as u64 > max_bytes {
            return Err(QuickJsExecutorError::PluginFault(anyhow::anyhow!(
                "server module exceeds {max_bytes} bytes"
            ))
            .into());
        }

        let source = std::str::from_utf8(script)
            .map(str::to_owned)
            .map_err(QuickJsExecutorError::plugin)?;

        let data = self.describe_source_string(source).await?;

        Ok(PluginData::new(Arc::new(data.value), data.raw_bytes))
    }
}

#[async_trait]
impl PluginExecutor for QuickJsPluginExecutor {
    async fn invoke(
        &self,
        invocation: PluginInvocation,
        runtime: Arc<dyn CanopyPluginRuntime>,
    ) -> Result<InvocationOutput, PluginExecutorError> {
        self.invoke_module(invocation, runtime)
            .await
            .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use std::{io::Cursor, sync::Arc, time::Duration};

    use canopy_protocol::{
        PluginDigest, PluginFilePath, PluginInstanceId, PluginName, PluginPolicy, PluginVersion,
        rpc::RpcCode,
    };
    use canopy_server_repositories::{
        plugin::{CompositeKey, Object as StoredObject, PluginInstance},
        tenant::TenantId,
        users::UserId,
    };
    use canopy_services::{
        plugins::MockPluginDataCache,
        rpc::{
            MockCanopyPluginRuntime, PluginDescriber, PluginExecutor, PluginExecutorError,
            PluginInvocation,
        },
    };
    use chrono::Utc;
    use serde_json::json;
    use uuid::Uuid;

    use crate::{QuickJsExecutorConfig, QuickJsPluginExecutor};

    fn test_plugin_name() -> PluginName {
        PluginName::new("@canopy/test").unwrap()
    }

    fn test_digest() -> PluginDigest {
        PluginDigest::new("a".repeat(64)).unwrap()
    }

    fn cache_with_script(script: &'static str) -> Arc<MockPluginDataCache> {
        let mut cache = MockPluginDataCache::new();

        cache.expect_open().returning(move |_, path| {
            if *path == PluginFilePath::server_module() {
                Ok(Some(Box::new(Cursor::new(script.as_bytes().to_vec()))))
            } else {
                Ok(None)
            }
        });

        Arc::new(cache)
    }

    fn test_invocation(function: &str, args: serde_json::Value) -> PluginInvocation {
        let now = Utc::now();
        let user_id = UserId::from(Uuid::new_v4());

        PluginInvocation {
            tenant_id: TenantId::from(Uuid::new_v4()),
            user_id,
            instance: PluginInstance {
                id: PluginInstanceId::from(Uuid::new_v4()),
                plugin: test_plugin_name(),
                parent: None,
                config: serde_json::Map::new(),
                metadata: serde_json::Map::new(),
                created_at: now,
                updated_at: now,
                created_by: user_id,
                updated_by: user_id,
            },
            digest: test_digest(),
            function: function.to_owned(),
            args: args.to_string(),
        }
    }

    #[tokio::test]
    async fn describe_returns_manifest() {
        let script = r#"
            export function describe() {
                return {
                    description: "Test plugin",
                    methods: [
                        {
                            name: "ping",
                            description: "Health check",
                            input_schema: { type: "object", properties: {} }
                        }
                    ]
                };
            }
        "#;

        let executor =
            QuickJsPluginExecutor::new(cache_with_script(script), QuickJsExecutorConfig::default());

        let described = executor.describe(&test_digest()).await.unwrap();

        assert_eq!(described.value.methods.len(), 1);
        assert_eq!(described.value.methods[0].name, "ping");
    }

    #[tokio::test]
    async fn describe_caches_manifest_when_enabled_and_skips_cache_when_disabled() {
        let script = r#"
            export async function describe() {
                return {
                    description: "Cached plugin",
                    methods: [],
                    events: []
                };
            }
        "#;

        let mut cached_store = MockPluginDataCache::new();
        let cached_bytes = script.as_bytes().to_vec();

        cached_store
            .expect_open()
            .once()
            .returning(move |_, _| Ok(Some(Box::new(Cursor::new(cached_bytes.clone())))));

        let cached_executor =
            QuickJsPluginExecutor::new(Arc::new(cached_store), QuickJsExecutorConfig::default());

        let first = cached_executor.describe(&test_digest()).await.unwrap();
        let second = cached_executor.describe(&test_digest()).await.unwrap();

        assert!(Arc::ptr_eq(&first.value, &second.value));

        let mut uncached_store = MockPluginDataCache::new();
        let uncached_bytes = script.as_bytes().to_vec();

        uncached_store
            .expect_open()
            .times(2)
            .returning(move |_, _| Ok(Some(Box::new(Cursor::new(uncached_bytes.clone())))));

        let uncached_executor = QuickJsPluginExecutor::new(
            Arc::new(uncached_store),
            QuickJsExecutorConfig {
                manifest_cache_capacity: None,
                ..QuickJsExecutorConfig::default()
            },
        );

        let first_uncached = uncached_executor.describe(&test_digest()).await.unwrap();
        let second_uncached = uncached_executor.describe(&test_digest()).await.unwrap();

        assert!(!Arc::ptr_eq(&first_uncached.value, &second_uncached.value));
    }

    #[tokio::test]
    async fn invoke_calls_async_runtime_and_emits_events() {
        let script = r#"
            export async function invoke(ctx, name, args) {
                if (name !== "save") {
                    throw { code: 12, message: "unknown method" };
                }

                const stored = await ctx.runtime.putObject({
                    key: { collectionKey: "items", rangeKey: args.id },
                    value: { title: args.title }
                });

                ctx.emitEvent("item.saved", { id: args.id, revision: stored.revision });

                return { saved: true, revision: stored.revision };
            }
        "#;

        let mut runtime = MockCanopyPluginRuntime::new();

        runtime.expect_put_object().returning(|put| {
            let user_id = UserId::from(Uuid::new_v4());

            Ok(StoredObject {
                key: CompositeKey {
                    collection_key: put.key.collection_key,
                    range_key: put.key.range_key,
                },
                revision: 7,
                created_at: Utc::now(),
                updated_at: None,
                created_by: user_id,
                updated_by: user_id,
                value: put.value,
            })
        });

        let executor =
            QuickJsPluginExecutor::new(cache_with_script(script), QuickJsExecutorConfig::default());

        let output = executor
            .invoke(
                test_invocation("save", json!({ "id": "a-1", "title": "Buy milk" })),
                Arc::new(runtime),
            )
            .await
            .unwrap();

        assert_eq!(output.data.value, json!({ "saved": true, "revision": 7 }));
        assert_eq!(output.events.value.len(), 1);
        assert_eq!(output.events.value[0].name, "item.saved");
        assert_eq!(
            output.events.value[0].payload,
            json!({ "id": "a-1", "revision": 7 })
        );
        assert_eq!(output.events.value[0].access, PluginPolicy::Inherited);
    }

    #[tokio::test]
    async fn invoke_maps_structured_plugin_status_error() {
        let script = r#"
            export async function invoke(_ctx, _name, _args) {
                throw { code: "not_found", message: "task not found", details: { id: "missing" } };
            }
        "#;

        let executor =
            QuickJsPluginExecutor::new(cache_with_script(script), QuickJsExecutorConfig::default());

        let error = executor
            .invoke(
                test_invocation("get", json!({ "id": "missing" })),
                Arc::new(MockCanopyPluginRuntime::new()),
            )
            .await
            .unwrap_err();

        match error {
            PluginExecutorError::PluginError(status) => {
                assert_eq!(status.value.code, RpcCode::NotFound);
                assert_eq!(status.value.message, "task not found");
                assert_eq!(status.value.details, Some(json!({ "id": "missing" })));
            }
            other => panic!("expected PluginError, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn invoke_enforces_timeout_on_infinite_loop() {
        let script = r#"
            export async function invoke() {
                while (true) {}
            }
        "#;

        let config = QuickJsExecutorConfig {
            invocation_timeout: Duration::from_millis(100),
            ..QuickJsExecutorConfig::default()
        };

        let executor = QuickJsPluginExecutor::new(cache_with_script(script), config);

        let error = executor
            .invoke(
                test_invocation("spin", json!({})),
                Arc::new(MockCanopyPluginRuntime::new()),
            )
            .await
            .unwrap_err();

        assert!(matches!(error, PluginExecutorError::Timeout));
    }

    #[tokio::test]
    async fn invoke_supports_create_agent_session_binding() {
        let script = r#"
            export async function invoke(ctx, _name, args) {
                const sessionId = await ctx.runtime.createAgentSession({
                    agentId: args.agentId,
                    prompt: args.prompt,
                    context: { source: "todo" },
                    subscriptions: [{ eventName: "todo.updated" }],
                });
                return { sessionId };
            }
        "#;

        let agent_id = canopy_protocol::UserId::from(uuid::Uuid::new_v4());
        let expected_session = canopy_protocol::AcpSessionId::from(uuid::Uuid::new_v4());

        let mut runtime = MockCanopyPluginRuntime::new();

        runtime
            .expect_create_agent_session()
            .once()
            .withf(move |req| {
                req.agent_id == agent_id
                    && req.prompt == "triage tasks"
                    && req.subscriptions.len() == 1
                    && req.subscriptions[0].event_name.as_deref() == Some("todo.updated")
            })
            .returning(move |_| Ok(expected_session));

        let executor =
            QuickJsPluginExecutor::new(cache_with_script(script), QuickJsExecutorConfig::default());

        let output = executor
            .invoke(
                test_invocation(
                    "trigger_agent",
                    json!({ "agentId": agent_id.to_string(), "prompt": "triage tasks" }),
                ),
                Arc::new(runtime),
            )
            .await
            .unwrap();

        assert_eq!(
            output.data.value,
            json!({ "sessionId": expected_session.to_string() })
        );
    }

    #[tokio::test]
    async fn invoke_exercises_all_runtime_bindings_and_wire_round_trips() {
        let script = r#"
            export async function invoke(ctx, _name, args) {
                const stored = await ctx.runtime.putObject({
                    key: { collectionKey: "items" },
                    value: { title: "root-item" },
                });

                const fetched = await ctx.runtime.getObject(stored.key);

                const firstPage = await ctx.runtime.queryObjects({
                    collectionKey: "items",
                    range: { start: "a", end: "z" },
                    limit: 10,
                    direction: "desc",
                });

                const secondPage = await ctx.runtime.queryObjects({
                    collectionKey: "items",
                    after: firstPage.next,
                    limit: 10,
                });

                const deleted = await ctx.runtime.deleteObject(stored.key);

                const child = await ctx.runtime.createInstance({
                    plugin: "@canopy/plugin-todo",
                    config: { title: "Sprint" },
                    metadata: { icon: "check" },
                });

                const childrenPage = await ctx.runtime.listChildren({
                    plugin: "@canopy/plugin-todo",
                    limit: 5,
                });

                const nextChildrenPage = await ctx.runtime.listChildren({
                    after: childrenPage.next,
                    limit: 5,
                });

                const fetchedChild = await ctx.runtime.getChildInstance(child.id);
                const updatedMeta = await ctx.runtime.updateMetadata({ pinned: true });
                const updatedConfig = await ctx.runtime.updateChildConfig(child.id, { title: "Sprint 2" });
                const updatedPolicy = await ctx.runtime.updateChildAccessPolicy(child.id, {
                    type: "membership",
                    users: [args.userId],
                });

                const deletedChild = await ctx.runtime.deleteChildInstance(child.id);

                const sessionId = await ctx.runtime.createAgentSession({
                    agentId: args.userId,
                    prompt: "summarize",
                });

                ctx.emitEvent("conformance.done", { childId: child.id }, { type: "public" });

                return {
                    hasRangeKeyProp: "rangeKey" in stored.key,
                    fetchedRevision: fetched.revision,
                    secondPageCount: secondPage.objects.length,
                    deletedRevision: deleted.revision,
                    childId: fetchedChild.id,
                    nextChildrenCount: nextChildrenPage.children.length,
                    updatedMetaId: updatedMeta.id,
                    updatedConfigId: updatedConfig.id,
                    updatedPolicyId: updatedPolicy.id,
                    deletedChildId: deletedChild.id,
                    sessionId,
                    tenantId: ctx.tenantId,
                    userId: ctx.userId,
                    instanceId: ctx.instanceId,
                };
            }
        "#;

        let now = Utc::now();
        let user_id = UserId::from(Uuid::new_v4());
        let child_id = PluginInstanceId::from(Uuid::new_v4());
        let session_id = canopy_protocol::AcpSessionId::from(Uuid::new_v4());

        let child_instance = PluginInstance {
            id: child_id,
            plugin: PluginName::new("@canopy/plugin-todo").unwrap(),
            parent: None,
            config: serde_json::Map::new(),
            metadata: serde_json::Map::new(),
            created_at: now,
            updated_at: now,
            created_by: user_id,
            updated_by: user_id,
        };

        let stored_object = StoredObject {
            key: CompositeKey {
                collection_key: canopy_server_repositories::plugin::CollectionKey::try_from(
                    "items".to_owned(),
                )
                .unwrap(),
                range_key: None,
            },
            revision: 3,
            created_at: now,
            updated_at: None,
            created_by: user_id,
            updated_by: user_id,
            value: json!({ "title": "root-item" }),
        };

        let mut runtime = MockCanopyPluginRuntime::new();

        runtime.expect_put_object().once().returning({
            let obj = stored_object.clone();
            move |_| Ok(obj.clone())
        });

        runtime
            .expect_get_object()
            .once()
            .withf(|key| key.collection_key.as_ref() == "items" && key.range_key.is_none())
            .returning({
                let obj = stored_object.clone();
                move |_| Ok(Some(obj.clone()))
            });

        runtime.expect_query_objects().times(2).returning({
            let obj = stored_object.clone();
            move |query| {
                if query.after.is_none() {
                    Ok(canopy_server_repositories::plugin::ObjectPage {
                        objects: vec![obj.clone()],
                        next: Some(canopy_server_repositories::plugin::ObjectCursor {
                            range_key: None,
                        }),
                    })
                } else {
                    Ok(canopy_server_repositories::plugin::ObjectPage {
                        objects: vec![],
                        next: None,
                    })
                }
            }
        });

        runtime.expect_delete_object().once().returning({
            let obj = stored_object.clone();
            move |_| Ok(Some(obj.clone()))
        });

        runtime.expect_create_instance().once().returning({
            let inst = child_instance.clone();
            move |_| Ok(inst.clone())
        });

        runtime.expect_list_children().times(2).returning({
            let inst = child_instance.clone();
            move |query| {
                if query.after.is_none() {
                    Ok(canopy_server_repositories::plugin::ChildPage {
                        children: vec![inst.clone()],
                        next: Some(canopy_server_repositories::plugin::ChildCursor {
                            created_at: now,
                            id: child_id,
                        }),
                    })
                } else {
                    Ok(canopy_server_repositories::plugin::ChildPage {
                        children: vec![],
                        next: None,
                    })
                }
            }
        });

        runtime
            .expect_get_child_instance()
            .once()
            .withf(move |id| *id == child_id)
            .returning({
                let inst = child_instance.clone();
                move |_| Ok(Some(inst.clone()))
            });

        runtime.expect_update_metadata().once().returning({
            let inst = child_instance.clone();
            move |_| Ok(inst.clone())
        });

        runtime
            .expect_update_child_config()
            .once()
            .withf(move |id, _| *id == child_id)
            .returning({
                let inst = child_instance.clone();
                move |_, _| Ok(inst.clone())
            });

        runtime
            .expect_update_child_access_policy()
            .once()
            .withf(move |id, policy| {
                *id == child_id
                    && *policy
                        == PluginPolicy::Membership {
                            users: vec![user_id],
                            groups: vec![],
                        }
            })
            .returning({
                let inst = child_instance.clone();
                move |_, _| Ok(inst.clone())
            });

        runtime
            .expect_delete_child_instance()
            .once()
            .withf(move |id| *id == child_id)
            .returning({
                let inst = child_instance.clone();
                move |_| Ok(Some(inst.clone()))
            });

        runtime
            .expect_create_agent_session()
            .once()
            .returning(move |_| Ok(session_id));

        let executor =
            QuickJsPluginExecutor::new(cache_with_script(script), QuickJsExecutorConfig::default());

        let invocation = test_invocation("conformance", json!({ "userId": user_id.to_string() }));
        let expected_tenant = invocation.tenant_id.to_string();
        let expected_user = invocation.user_id.to_string();
        let expected_instance = invocation.instance.id.to_string();

        let output = executor
            .invoke(invocation, Arc::new(runtime))
            .await
            .unwrap();

        assert_eq!(
            output.data.value,
            json!({
                "hasRangeKeyProp": false,
                "fetchedRevision": 3,
                "secondPageCount": 0,
                "deletedRevision": 3,
                "childId": child_id.to_string(),
                "nextChildrenCount": 0,
                "updatedMetaId": child_id.to_string(),
                "updatedConfigId": child_id.to_string(),
                "updatedPolicyId": child_id.to_string(),
                "deletedChildId": child_id.to_string(),
                "sessionId": session_id.to_string(),
                "tenantId": expected_tenant,
                "userId": expected_user,
                "instanceId": expected_instance,
            })
        );

        assert_eq!(output.events.value.len(), 1);
        assert_eq!(output.events.value[0].name, "conformance.done");
        assert_eq!(output.events.value[0].access, PluginPolicy::Public);
    }

    #[tokio::test]
    async fn describe_and_invoke_support_default_exported_service_class() {
        let script = r#"
            class BaseService {
                constructor(ctx) {
                    this.ctx = ctx;
                }

                static describe() {
                    return {
                        description: this.serviceDescription,
                        methods: [
                            {
                                name: "greet",
                                description: "Greet a user",
                                input_schema: {
                                    type: "object",
                                    properties: { name: { type: "string" } },
                                    required: ["name"]
                                }
                            }
                        ]
                    };
                }

                static async invoke(ctx, name, args) {
                    const instance = new this(ctx);
                    const params = Array.isArray(args) ? args : [args.name];
                    return await instance[name](...params);
                }
            }

            export default class GreeterService extends BaseService {
                static serviceDescription = "Greeter service";

                async greet(name) {
                    return { message: `hello ${name}`, instanceId: this.ctx.instanceId };
                }
            }
        "#;

        let executor =
            QuickJsPluginExecutor::new(cache_with_script(script), QuickJsExecutorConfig::default());

        let described = executor.describe(&test_digest()).await.unwrap();

        assert_eq!(
            described.value.description.as_deref(),
            Some("Greeter service")
        );
        assert_eq!(described.value.methods.len(), 1);
        assert_eq!(described.value.methods[0].name, "greet");

        let positional_invocation = test_invocation("greet", json!(["Ada"]));
        let expected_instance = positional_invocation.instance.id.to_string();

        let positional_output = executor
            .invoke(
                positional_invocation,
                Arc::new(MockCanopyPluginRuntime::new()),
            )
            .await
            .unwrap();

        assert_eq!(
            positional_output.data.value,
            json!({ "message": "hello Ada", "instanceId": expected_instance })
        );

        let named_invocation = test_invocation("greet", json!({ "name": "Grace" }));
        let expected_named_instance = named_invocation.instance.id.to_string();

        let named_output = executor
            .invoke(named_invocation, Arc::new(MockCanopyPluginRuntime::new()))
            .await
            .unwrap();

        assert_eq!(
            named_output.data.value,
            json!({ "message": "hello Grace", "instanceId": expected_named_instance })
        );
    }

    #[tokio::test]
    async fn exposes_stdlib_web_crypto_and_module_imports() {
        let script = r#"
            import { randomUUID } from "crypto";

            export function describe() {
                return { methods: [] };
            }

            export async function invoke() {
                const a = crypto.randomUUID();
                const b = randomUUID();

                const backing = new Uint8Array(12);
                const slice = backing.subarray(2, 10);
                const returned = crypto.getRandomValues(slice);

                const digest = await crypto.subtle.digest(
                    "SHA-256",
                    new Uint8Array([104, 105]),
                );

                return {
                    a,
                    b,
                    sameRef: returned === slice,
                    prefixZero: backing[0] === 0 && backing[1] === 0,
                    suffixZero: backing[10] === 0 && backing[11] === 0,
                    sliceHasNonZero: Array.from(slice).some((byte) => byte !== 0),
                    digestByteLength: digest.byteLength,
                };
            }
        "#;

        let executor =
            QuickJsPluginExecutor::new(cache_with_script(script), QuickJsExecutorConfig::default());

        let output = executor
            .invoke(
                test_invocation("check", json!({})),
                Arc::new(MockCanopyPluginRuntime::new()),
            )
            .await
            .unwrap();

        let value = &output.data.value;
        let uuid_a = value["a"].as_str().unwrap().parse::<Uuid>().unwrap();
        let uuid_b = value["b"].as_str().unwrap().parse::<Uuid>().unwrap();

        assert_eq!(uuid_a.get_version_num(), 4);
        assert_eq!(uuid_b.get_version_num(), 4);
        assert_ne!(uuid_a, uuid_b);
        assert_eq!(value["sameRef"], json!(true));
        assert_eq!(value["prefixZero"], json!(true));
        assert_eq!(value["suffixZero"], json!(true));
        assert_eq!(value["sliceHasNonZero"], json!(true));
        assert_eq!(value["digestByteLength"], json!(32));
    }

    #[tokio::test]
    async fn invoke_supports_user_profile_and_roster_bindings() {
        let script = r#"
            export async function invoke(ctx, _name, args) {
                const single = await ctx.runtime.getUser(args.humanId);
                const batch = await ctx.runtime.getUsers([args.humanId, args.agentId]);
                const page = await ctx.runtime.listUsers({
                    query: "al",
                    kinds: ["human", "agent"],
                    limit: 10,
                });

                return { single, batch, page };
            }
        "#;

        let human_id = canopy_protocol::UserId::from(Uuid::new_v4());
        let agent_id = canopy_protocol::UserId::from(Uuid::new_v4());

        let human = canopy_services::rpc::UserProfile {
            user_id: human_id,
            kind: canopy_services::rpc::UserKind::Human,
            role: canopy_services::rpc::UserRole::Member,
            status: canopy_services::rpc::UserStatus::Active,
            display_name: "Alice".to_owned(),
            email: Some("alice@example.com".to_owned()),
            description: None,
        };

        let agent = canopy_services::rpc::UserProfile {
            user_id: agent_id,
            kind: canopy_services::rpc::UserKind::Agent,
            role: canopy_services::rpc::UserRole::Member,
            status: canopy_services::rpc::UserStatus::Active,
            display_name: "Al Bot".to_owned(),
            email: None,
            description: Some("Triage assistant".to_owned()),
        };

        let mut runtime = MockCanopyPluginRuntime::new();

        {
            let human = human.clone();
            runtime
                .expect_get_user()
                .once()
                .withf(move |id| *id == human_id)
                .returning(move |_| Ok(Some(human.clone())));
        }

        {
            let human = human.clone();
            let agent = agent.clone();
            runtime
                .expect_get_users()
                .once()
                .withf(move |ids| ids == &[human_id, agent_id])
                .returning(move |_| Ok(vec![human.clone(), agent.clone()]));
        }

        {
            let human = human.clone();
            let agent = agent.clone();
            runtime
                .expect_list_users()
                .once()
                .withf(|query| {
                    query.query.as_deref() == Some("al")
                        && query.kinds
                            == vec![
                                canopy_services::rpc::UserKind::Human,
                                canopy_services::rpc::UserKind::Agent,
                            ]
                        && query.limit.get() == 10
                        && !query.include_inactive
                })
                .returning(move |_| {
                    Ok(canopy_services::rpc::InstanceUserProfilePage {
                        users: vec![agent.clone(), human.clone()],
                        next: None,
                    })
                });
        }

        let executor =
            QuickJsPluginExecutor::new(cache_with_script(script), QuickJsExecutorConfig::default());

        let output = executor
            .invoke(
                test_invocation(
                    "users",
                    json!({
                        "humanId": human_id.to_string(),
                        "agentId": agent_id.to_string(),
                    }),
                ),
                Arc::new(runtime),
            )
            .await
            .unwrap();

        let value = &output.data.value;

        assert_eq!(value["single"]["displayName"], json!("Alice"));
        assert_eq!(value["single"]["email"], json!("alice@example.com"));
        assert_eq!(value["batch"].as_array().unwrap().len(), 2);
        assert_eq!(value["batch"][1]["kind"], json!("agent"));
        assert_eq!(value["batch"][1]["description"], json!("Triage assistant"));
        assert_eq!(value["page"]["users"].as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn invoke_exposes_list_installed_plugins_binding() {
        let script = r#"
            export async function invoke(ctx, name) {
                if (name !== "installed") {
                    throw new Error("unexpected");
                }

                return await ctx.runtime.listInstalledPlugins();
            }
        "#;

        let mut runtime = MockCanopyPluginRuntime::new();

        runtime
            .expect_list_installed_plugins()
            .once()
            .returning(|| {
                Ok(vec![canopy_services::rpc::InstalledPluginSummary {
                    name: PluginName::new("@canopy/plugin-chat").unwrap(),
                    version: PluginVersion::new("1.0.0").unwrap(),
                    display_name: Some("Channel".into()),
                    description: Some("Team chat".into()),
                    config_schema: Some(json!({ "type": "object", "properties": {} })),
                }])
            });

        let executor =
            QuickJsPluginExecutor::new(cache_with_script(script), QuickJsExecutorConfig::default());

        let output = executor
            .invoke(test_invocation("installed", json!({})), Arc::new(runtime))
            .await
            .unwrap();

        let list = output.data.value.as_array().unwrap();

        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["name"], json!("@canopy/plugin-chat"));
        assert_eq!(list[0]["version"], json!("1.0.0"));
        assert_eq!(list[0]["displayName"], json!("Channel"));
        assert_eq!(list[0]["description"], json!("Team chat"));
    }

    #[tokio::test]
    async fn describe_source_inspects_in_memory_module_without_reading_cache() {
        let script = br#"
            export function describe() {
                return {
                    description: "In-memory inspected plugin",
                    methods: [],
                    events: [],
                };
            }
        "#;

        let mut cache = MockPluginDataCache::new();
        cache.expect_open().times(0);

        let executor =
            QuickJsPluginExecutor::new(Arc::new(cache), QuickJsExecutorConfig::default());

        let described = executor.describe_source(script).await.unwrap();

        assert_eq!(
            described.value.description.as_deref(),
            Some("In-memory inspected plugin"),
        );
    }
}
