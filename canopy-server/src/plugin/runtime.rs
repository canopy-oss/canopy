//! One-shot operation execution.
//!
//! Each invoke:
//! 1. creates a fresh `Store` + `Instance` for the plugin;
//! 2. writes the `HostContext` and args JSON into the plugin's linear
//!    memory (through its `canopy_alloc` export);
//! 3. calls the operation export;
//! 4. reads the envelope JSON back out and drops everything.

use anyhow::{anyhow, Context, Result};
use wasmtime::{Engine, Extern, Memory, Store};

use crate::plugin::host::HostData;
use crate::plugin::Plugin;

/// The identity and grants under which an operation runs.
pub struct Invocation {
    pub tenant_id: String,
    pub actor: String,
    pub capabilities: Vec<String>,
}

/// Runs `operation` with `args_json` and returns the plugin envelope JSON.
pub async fn invoke(
    plugin: &Plugin,
    invocation: &Invocation,
    operation: &str,
    args_json: &serde_json::Value,
) -> Result<String> {
    let engine: &Engine = plugin.module.engine();
    let mut store = Store::new(engine, HostData {
        repository: plugin.repository.clone(),
        plugin: plugin.name.clone(),
    });

    let instance = plugin
        .linker
        .instantiate_async(&mut store, &plugin.module)
        .await
        .with_context(|| format!("instantiate plugin '{}'", plugin.name))?;

    let ctx = serde_json::json!({
        "tenant_id": invocation.tenant_id,
        "actor": invocation.actor,
        "plugin": plugin.name,
        "capabilities": invocation.capabilities,
    });
    let ctx_json = ctx.to_string();
    let args_json = args_json.to_string();

    let (ctx_ptr, ctx_len) = write_bytes(&mut store, &instance, ctx_json.as_bytes()).await?;
    let (args_ptr, args_len) = write_bytes(&mut store, &instance, args_json.as_bytes()).await?;

    let func: wasmtime::TypedFunc<(i32, i32, i32, i32), i64> = instance
        .get_typed_func(&mut store, operation)
        .with_context(|| format!("plugin '{}' has no operation '{operation}'", plugin.name))?;

    let packed = func
        .call_async(&mut store, (ctx_ptr, ctx_len, args_ptr, args_len))
        .await
        .with_context(|| format!("call operation '{operation}'"))?;

    let (ptr, len) = ((packed >> 32) as i32, (packed & 0xFFFF_FFFF) as i32);
    read_envelope(&mut store, &instance, ptr, len)
}

/// Allocates through the plugin's `canopy_alloc` and copies `bytes` in.
async fn write_bytes(
    store: &mut Store<HostData>,
    instance: &wasmtime::Instance,
    bytes: &[u8],
) -> Result<(i32, i32)> {
    let len = i32::try_from(bytes.len()).map_err(|_| anyhow!("buffer too large"))?;
    let alloc: wasmtime::TypedFunc<i32, i32> =
        instance.get_typed_func(&mut *store, "canopy_alloc")?;
    let ptr = alloc.call_async(&mut *store, len).await?;
    let memory = memory_of(&mut *store, instance)?;
    let data = memory.data_mut(&mut *store);
    let start = usize::try_from(ptr).map_err(|_| anyhow!("bad allocator pointer {ptr}"))?;
    let slice = data
        .get_mut(start..start + bytes.len())
        .ok_or_else(|| anyhow!("allocator returned out-of-bounds pointer {ptr}"))?;
    slice.copy_from_slice(bytes);
    Ok((ptr, len))
}

fn memory_of(
    store: &mut Store<HostData>,
    instance: &wasmtime::Instance,
) -> Result<Memory> {
    let memory: Memory = instance
        .get_export(store, "memory")
        .and_then(Extern::into_memory)
        .ok_or_else(|| anyhow!("plugin did not export `memory`"))?;
    Ok(memory)
}

fn read_envelope(
    store: &mut Store<HostData>,
    instance: &wasmtime::Instance,
    ptr: i32,
    len: i32,
) -> Result<String> {
    let memory = memory_of(store, instance)?;
    let data = memory.data(store);
    let start = usize::try_from(ptr).map_err(|_| anyhow!("bad result pointer {ptr}"))?;
    let len = usize::try_from(len).map_err(|_| anyhow!("bad result length {len}"))?;
    let bytes = data
        .get(start..start + len)
        .ok_or_else(|| anyhow!("result buffer {ptr}:{len} out of bounds"))?;
    Ok(String::from_utf8_lossy(bytes).into_owned())
}
