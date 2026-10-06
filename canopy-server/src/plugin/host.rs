//! Wasmtime host services imported by a plugin's `server.wasm`.
//!
//! The import contract is defined by `canopy-plugin-sdk` (see its `runtime`
//! module). Every import reads its string arguments from the plugin's linear
//! memory and, when it returns data, allocates a buffer through the plugin's
//! own `canopy_alloc` export so the SDK can free it with its own allocator.
//!
//! A future that resolves to `Err` surfaces to the plugin as a wasm trap,
//! which the one-shot runtime turns into an operation error response.

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::anyhow;
use canopy_server_repositories::object_store::{
    CompositeKey, Direction, Key, ObjectRepository, Put, Query,
};
use tracing::{debug, error, info};
use uuid::Uuid;
use wasmtime::{Caller, Engine, Extern, Func, Linker, Memory, Val};

/// Per-instance host state, shared with every host function.
pub struct HostData {
    pub repository: Arc<dyn ObjectRepository + Send + Sync>,
    /// Plugin name, used to namespace repository collections.
    pub plugin: String,
}

impl Clone for HostData {
    fn clone(&self) -> Self {
        Self {
            repository: self.repository.clone(),
            plugin: self.plugin.clone(),
        }
    }
}

/// Builds a linker with the full host service surface.
///
/// The repository is not captured here: it lives in the per-invocation
/// `HostData`, so a single `Linker` can be shared across plugins and
/// requests.
pub fn build_linker(engine: &Engine) -> wasmtime::Result<Linker<HostData>> {
    let mut linker = Linker::new(engine);
    linker.func_wrap_async(
        "env",
        "canopy_repo_get",
        move |caller: Caller<'_, HostData>, args: (i32, i32, i32, i32)| {
            boxed(repo_get(caller, args.0, args.1, args.2, args.3))
        },
    )?;
    linker.func_wrap_async(
        "env",
        "canopy_repo_put",
        move |caller: Caller<'_, HostData>, args: (i32, i32, i32, i32, i32, i32)| {
            boxed(repo_put(
                caller, args.0, args.1, args.2, args.3, args.4, args.5,
            ))
        },
    )?;
    linker.func_wrap_async(
        "env",
        "canopy_repo_query",
        move |caller: Caller<'_, HostData>, args: (i32, i32, i32, i32)| {
            boxed(repo_query(caller, args.0, args.1, args.2, args.3))
        },
    )?;
    linker.func_wrap_async(
        "env",
        "canopy_repo_delete",
        move |caller: Caller<'_, HostData>, args: (i32, i32, i32, i32)| {
            boxed(repo_delete(caller, args.0, args.1, args.2, args.3))
        },
    )?;
    linker.func_wrap_async(
        "env",
        "canopy_log",
        move |caller: Caller<'_, HostData>, args: (i32, i32, i32)| {
            boxed(host_log(caller, args.0, args.1, args.2))
        },
    )?;
    linker.func_wrap_async(
        "env",
        "canopy_uuid",
        move |caller: Caller<'_, HostData>, (): ()| boxed(host_uuid(caller)),
    )?;
    linker.func_wrap_async(
        "env",
        "canopy_now",
        move |caller: Caller<'_, HostData>, (): ()| boxed(host_now(caller)),
    )?;
    Ok(linker)
}

/// Boxes a concrete future as the `Box<dyn Future + Send>` that
/// `func_wrap_async` requires. `Args = wasmtime::Result<R>` so an `Err`
/// future surfaces to the plugin as a wasm trap.
fn boxed<'a, R, F>(fut: F) -> Box<dyn Future<Output = wasmtime::Result<R>> + Send + 'a>
where
    R: wasmtime::WasmRet + Send + 'a,
    F: Future<Output = wasmtime::Result<R>> + Send + 'a,
{
    Box::new(fut)
}

// ---------------------------------------------------------------------------
// Memory helpers
// ---------------------------------------------------------------------------

fn memory_of(caller: &mut Caller<'_, HostData>) -> wasmtime::Result<Memory> {
    caller
        .get_export("memory")
        .and_then(Extern::into_memory)
        .ok_or_else(|| anyhow!("plugin did not export `memory`"))
}

fn read_str(caller: &mut Caller<'_, HostData>, ptr: i32, len: i32) -> wasmtime::Result<String> {
    let len = usize::try_from(len).map_err(|_| anyhow!("bad string length {len}"))?;
    let start = usize::try_from(ptr).map_err(|_| anyhow!("bad pointer {ptr}"))?;
    let memory = memory_of(caller)?;
    let data = memory.data(caller);
    let bytes = data
        .get(start..start + len)
        .ok_or_else(|| anyhow!("string {ptr}:{len} out of bounds"))?;
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

/// Allocates through the plugin's `canopy_alloc` export (a re-entrant wasm
/// call) and copies `bytes` into the plugin's linear memory. Returns the
/// packed `(ptr << 32) | len` the SDK expects.
async fn write_bytes(caller: &mut Caller<'_, HostData>, bytes: &[u8]) -> wasmtime::Result<i64> {
    let len = i32::try_from(bytes.len()).map_err(|_| anyhow!("buffer too large"))?;
    let alloc: Func = caller
        .get_export("canopy_alloc")
        .and_then(Extern::into_func)
        .ok_or_else(|| anyhow!("plugin did not export `canopy_alloc`"))?;
    let mut results = [Val::I32(0)];
    alloc
        .call_async(&mut *caller, &[Val::I32(len)], &mut results)
        .await?;
    let ptr = results[0].unwrap_i32();
    let memory = memory_of(&mut *caller)?;
    let data = memory.data_mut(&mut *caller);
    let start = usize::try_from(ptr).map_err(|_| anyhow!("bad allocator pointer {ptr}"))?;
    let slice = data
        .get_mut(start..start + bytes.len())
        .ok_or_else(|| anyhow!("allocator returned out-of-bounds pointer {ptr}"))?;
    slice.copy_from_slice(bytes);
    Ok((((ptr as u64) << 32) | (bytes.len() as u64)) as i64)
}

/// Zero-length result: the SDK reads `ptr == 0` as absent/failure.
const EMPTY: i64 = 0;

/// The plugin's collections are namespaced: `<plugin>:<collection>`.
fn collection_key(data: &HostData, collection: &str) -> Key {
    Key::from(format!("{}:{}", data.plugin, collection))
}

/// Clones the host data so repository calls don't hold a borrow on the caller.
fn take_data(caller: &mut Caller<'_, HostData>) -> HostData {
    caller.data().clone()
}

// ---------------------------------------------------------------------------
// Repository services
// ---------------------------------------------------------------------------

/// `canopy_repo_get(collection, collection_len, key, key_len) -> packed`
async fn repo_get(
    mut caller: Caller<'_, HostData>,
    cptr: i32,
    clen: i32,
    kptr: i32,
    klen: i32,
) -> wasmtime::Result<i64> {
    let data = take_data(&mut caller);
    let collection = read_str(&mut caller, cptr, clen)?;
    let key = read_str(&mut caller, kptr, klen)?;
    let found = data
        .repository
        .get(CompositeKey {
            collection_key: collection_key(&data, &collection),
            range_key: Some(Key::new(key)),
        })
        .await
        .map_err(|e| anyhow!("repository get: {e}"))?;
    match found {
        None => Ok(EMPTY),
        Some(object) => {
            let payload = serde_json::json!({ "value": object.value }).to_string();
            write_bytes(&mut caller, payload.as_bytes()).await
        }
    }
}

/// `canopy_repo_put(collection, collection_len, key, key_len, value, value_len) -> packed`
async fn repo_put(
    mut caller: Caller<'_, HostData>,
    cptr: i32,
    clen: i32,
    kptr: i32,
    klen: i32,
    vptr: i32,
    vlen: i32,
) -> wasmtime::Result<i64> {
    let data = take_data(&mut caller);
    let collection = read_str(&mut caller, cptr, clen)?;
    let key = read_str(&mut caller, kptr, klen)?;
    let value_json = read_str(&mut caller, vptr, vlen)?;
    let value: serde_json::Value = serde_json::from_str(&value_json)
        .map_err(|e| anyhow!("repository put: value is not valid JSON: {e}"))?;
    let stored = data
        .repository
        .put(Put {
            key: CompositeKey {
                collection_key: collection_key(&data, &collection),
                range_key: Some(Key::new(key)),
            },
            value,
        })
        .await
        .map_err(|e| anyhow!("repository put: {e}"))?;
    let payload = serde_json::json!({ "value": stored.value }).to_string();
    write_bytes(&mut caller, payload.as_bytes()).await
}

/// `canopy_repo_query(collection, collection_len, limit, direction) -> packed`
async fn repo_query(
    mut caller: Caller<'_, HostData>,
    cptr: i32,
    clen: i32,
    limit: i32,
    direction: i32,
) -> wasmtime::Result<i64> {
    let data = take_data(&mut caller);
    let collection = read_str(&mut caller, cptr, clen)?;
    let objects = data
        .repository
        .query(Query {
            collection_key: collection_key(&data, &collection),
            range: None,
            limit: limit.max(0) as usize,
            direction: if direction == 1 {
                Direction::Desc
            } else {
                Direction::Asc
            },
        })
        .await
        .map_err(|e| anyhow!("repository query: {e}"))?;
    let payload = serde_json::json!(
        objects
            .iter()
            .map(|o| serde_json::json!({ "value": o.value }))
            .collect::<Vec<_>>()
    )
    .to_string();
    write_bytes(&mut caller, payload.as_bytes()).await
}

/// `canopy_repo_delete(collection, collection_len, key, key_len) -> u32`
async fn repo_delete(
    mut caller: Caller<'_, HostData>,
    cptr: i32,
    clen: i32,
    kptr: i32,
    klen: i32,
) -> wasmtime::Result<i32> {
    let data = take_data(&mut caller);
    let collection = read_str(&mut caller, cptr, clen)?;
    let key = read_str(&mut caller, kptr, klen)?;
    let removed = data
        .repository
        .delete(CompositeKey {
            collection_key: collection_key(&data, &collection),
            range_key: Some(Key::new(key)),
        })
        .await
        .map_err(|e| anyhow!("repository delete: {e}"))?;
    Ok(if removed.is_some() { 1 } else { 0 })
}

// ---------------------------------------------------------------------------
// Utility services
// ---------------------------------------------------------------------------

/// `canopy_log(level, message_ptr, message_len)` — 0 = info, 1 = debug, 2 = error.
async fn host_log(
    mut caller: Caller<'_, HostData>,
    level: i32,
    mptr: i32,
    mlen: i32,
) -> wasmtime::Result<()> {
    let message = read_str(&mut caller, mptr, mlen)?;
    match level {
        0 => info!(target: "plugin", "{}", message),
        1 => debug!(target: "plugin", "{}", message),
        _ => error!(target: "plugin", "{}", message),
    }
    Ok(())
}

/// `canopy_uuid() -> packed` of a fresh v4 UUID string.
async fn host_uuid(mut caller: Caller<'_, HostData>) -> wasmtime::Result<i64> {
    write_bytes(&mut caller, Uuid::new_v4().to_string().as_bytes()).await
}

/// `canopy_now() -> u64` Unix epoch milliseconds.
async fn host_now(_caller: Caller<'_, HostData>) -> wasmtime::Result<i64> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d: Duration| d.as_millis() as i64)
        .unwrap_or(0);
    Ok(millis)
}
