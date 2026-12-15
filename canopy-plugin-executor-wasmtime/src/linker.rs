use wasmtime::{
    Engine, Store,
    component::{Component, HasSelf, Linker},
};
use wasmtime_wasi::{
    clocks::{WasiClocks, WasiClocksCtxView},
    p2::bindings::{clocks, random},
    random::WasiRandom,
};

use crate::{CanopyServerPlugin, ExecutionState, WasmtimeExecutorError, canopy};

/// Wasmtime component linker configured with Canopy host imports and allowed WASI interfaces.
pub(crate) struct CanopyWasmLinker {
    inner: Linker<ExecutionState>,
}

impl CanopyWasmLinker {
    pub(crate) fn new(engine: &Engine) -> Result<Self, WasmtimeExecutorError> {
        let mut inner: Linker<ExecutionState> = Linker::new(engine);

        canopy::server_plugin::plugin_runtime_service::add_to_linker::<_, HasSelf<_>>(
            &mut inner,
            |state| state,
        )?;

        clocks::wall_clock::add_to_linker::<_, WasiClocks>(&mut inner, |state| {
            WasiClocksCtxView {
                ctx: &mut state.clocks,
                table: &mut state.table,
            }
        })?;

        clocks::monotonic_clock::add_to_linker::<_, WasiClocks>(&mut inner, |state| {
            WasiClocksCtxView {
                ctx: &mut state.clocks,
                table: &mut state.table,
            }
        })?;

        random::random::add_to_linker::<_, WasiRandom>(&mut inner, |state| &mut state.random)?;
        random::insecure::add_to_linker::<_, WasiRandom>(&mut inner, |state| &mut state.random)?;
        random::insecure_seed::add_to_linker::<_, WasiRandom>(&mut inner, |state| {
            &mut state.random
        })?;

        Ok(Self { inner })
    }

    pub(crate) async fn instantiate(
        &self,
        store: &mut Store<ExecutionState>,
        component: &Component,
    ) -> wasmtime::Result<CanopyServerPlugin> {
        CanopyServerPlugin::instantiate_async(store, component, &self.inner).await
    }
}

#[cfg(test)]
mod tests {
    use wasmtime::Config;

    use super::*;

    #[test]
    fn linker_exposes_only_selected_wasi_interfaces() {
        let mut config = Config::new();
        config
            .wasm_component_model(true)
            .wasm_component_model_async(true)
            .concurrency_support(true);

        let engine = Engine::new(&config).unwrap();
        let linker = CanopyWasmLinker::new(&engine).unwrap();

        for (interface, function, result) in [
            (
                "wasi:clocks/wall-clock@0.2.0",
                "resolution",
                "(record (field \"seconds\" u64) (field \"nanoseconds\" u32))",
            ),
            ("wasi:clocks/monotonic-clock@0.2.0", "now", "u64"),
            ("wasi:random/random@0.2.0", "get-random-u64", "u64"),
            (
                "wasi:random/insecure@0.2.0",
                "get-insecure-random-u64",
                "u64",
            ),
            (
                "wasi:random/insecure-seed@0.2.0",
                "insecure-seed",
                "(tuple u64 u64)",
            ),
        ] {
            let (types, result) = if interface.starts_with("wasi:clocks/wall-clock") {
                (
                    format!(
                        "(type $raw {result}) (export \"datetime\" (type $datetime (eq $raw)))"
                    ),
                    "$datetime",
                )
            } else {
                (String::new(), result)
            };

            let wat = format!(
                "(component (import \"{interface}\" (instance {types} (export \"{function}\" (func (result {result}))))))"
            );

            let component = Component::new(&engine, &wat)
                .unwrap_or_else(|error| panic!("{interface}: {error:?}\n{wat}"));

            linker.inner.instantiate_pre(&component).unwrap();
        }

        for (interface, exports) in [
            (
                "wasi:filesystem/types@0.2.0",
                "(export \"descriptor\" (type (sub resource)))",
            ),
            (
                "wasi:sockets/network@0.2.0",
                "(export \"network\" (type (sub resource)))",
            ),
            (
                "wasi:cli/environment@0.2.0",
                "(export \"get-environment\" (func (result (list (tuple string string)))))",
            ),
            (
                "wasi:io/streams@0.2.0",
                "(export \"output-stream\" (type (sub resource)))",
            ),
        ] {
            let wat = format!("(component (import \"{interface}\" (instance {exports})))");

            let component = Component::new(&engine, &wat)
                .unwrap_or_else(|error| panic!("{interface}: {error:?}\n{wat}"));

            assert!(
                linker.inner.instantiate_pre(&component).is_err(),
                "{interface} should be unresolved"
            );
        }
    }
}
