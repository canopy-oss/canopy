//! Loads `.canopy` packages (zip archives) into an in-memory registry.
//!
//! Each package contains:
//! - `manifest.json` — name, description, and operation metadata
//! - `server.wasm` — the one-shot server module
//! - `client.js` / `client_bg.wasm` — the wasm-bindgen client artifacts

pub mod host;
pub mod runtime;

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use anyhow::{anyhow, Context, Result};
use canopy_server_repositories::object_store::ObjectRepository;
use wasmtime::{Engine, Linker, Module};

use crate::plugin::host::HostData;

type Repo = Arc<dyn ObjectRepository + Send + Sync>;

pub struct Plugin {
    pub name: String,
    pub manifest: serde_json::Value,
    pub client_js: Vec<u8>,
    pub client_bg_wasm: Vec<u8>,
    /// Shared repository handle for building per-invocation `HostData`.
    pub repository: Repo,
    pub module: Module,
    pub linker: Arc<Linker<HostData>>,
}

impl Plugin {
    /// The union of all permissions declared by this plugin's operations.
    pub fn declared_capabilities(&self) -> Vec<String> {
        let mut caps: Vec<String> = Vec::new();
        if let Some(ops) = self.manifest.get("operations").and_then(|o| o.as_array()) {
            for op in ops {
                if let Some(perms) = op.get("permissions").and_then(|p| p.as_array()) {
                    for perm in perms {
                        if let Some(p) = perm.as_str() {
                            if !caps.contains(&p.to_string()) {
                                caps.push(p.to_string());
                            }
                        }
                    }
                }
            }
        }
        caps
    }
}

pub struct PluginRegistry {
    plugins: BTreeMap<String, Arc<Plugin>>,
}

impl PluginRegistry {
    /// Loads every `*.canopy` package in `dir` (missing dir = empty registry).
    pub fn load_dir(engine: &Engine, repository: Repo, dir: &Path) -> Result<Self> {
        let mut plugins = BTreeMap::new();
        if dir.is_dir() {
            for entry in std::fs::read_dir(dir).with_context(|| format!("read plugin dir {dir:?}"))? {
                let entry = entry?;
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("canopy") {
                    let bytes = std::fs::read(&path).with_context(|| format!("read {path:?}"))?;
                    let plugin = load_package(&bytes, engine, repository.clone())?;
                    plugins.insert(plugin.name.clone(), plugin);
                }
            }
        }
        Ok(Self { plugins })
    }

    pub fn get(&self, name: &str) -> Option<Arc<Plugin>> {
        self.plugins.get(name).cloned()
    }

    pub fn all(&self) -> Vec<Arc<Plugin>> {
        self.plugins.values().cloned().collect()
    }
}

fn load_package(bytes: &[u8], engine: &Engine, repository: Repo) -> Result<Arc<Plugin>> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .context("open .canopy archive")?;

    let mut manifest: Option<Vec<u8>> = None;
    let mut server_wasm: Option<Vec<u8>> = None;
    let mut client_js: Option<Vec<u8>> = None;
    let mut client_bg_wasm: Option<Vec<u8>> = None;

    for i in 0..archive.len() {
        let mut file = archive.by_index(i)?;
        let name = file.name().to_string();
        let mut buf = Vec::new();
        file.read_to_end(&mut buf)?;
        match name.as_str() {
            "manifest.json" => manifest = Some(buf),
            "server.wasm" => server_wasm = Some(buf),
            "client.js" => client_js = Some(buf),
            "client_bg.wasm" => client_bg_wasm = Some(buf),
            _ => {}
        }
    }

    let manifest_bytes = manifest
        .ok_or_else(|| anyhow!("package is missing manifest.json"))?;
    let manifest: serde_json::Value =
        serde_json::from_slice(&manifest_bytes).context("parse manifest.json")?;
    let name = manifest
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("manifest is missing `name`"))?
        .to_string();
    let server_wasm =
        server_wasm.ok_or_else(|| anyhow!("package is missing server.wasm"))?;
    let client_js = client_js.ok_or_else(|| anyhow!("package is missing client.js"))?;
    let client_bg_wasm =
        client_bg_wasm.ok_or_else(|| anyhow!("package is missing client_bg.wasm"))?;

    let module =
        Module::new(engine, server_wasm).with_context(|| format!("compile '{name}' server.wasm"))?;
    let linker = Arc::new(host::build_linker(engine)?);

    Ok(Arc::new(Plugin {
        name,
        manifest,
        client_js,
        client_bg_wasm,
        repository: repository.clone(),
        module,
        linker,
    }))
}
