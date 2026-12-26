use std::{
    collections::BTreeMap,
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use canopy_plugin_executor_quickjs::{QuickJsExecutorConfig, QuickJsPluginExecutor};
use canopy_protocol::JsonObject;
use canopy_protocol::PluginFilePath;
use canopy_services::rpc::PluginDescriber;
use chrono::Utc;
use walkdir::WalkDir;

use crate::build::{PluginBuildError, bundle_project_in_memory};

use self::{
    runtime::{DevWsMessage, SandboxPluginCache, SandboxSeed, SandboxState},
    server::{DevServerState, WebRuntimeAssets, router},
};

mod live;
mod runtime;
mod server;

const WATCH_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Input parameters for [`run_dev_sandbox`].
#[derive(Debug, Clone)]
pub struct DevRequest {
    pub dir: Option<PathBuf>,
    pub port: u16,
    pub plugin_sdk: Option<PathBuf>,
    pub web_assets: Option<PathBuf>,
    pub config: Option<String>,
    pub seed: Option<PathBuf>,
    pub children: Vec<PathBuf>,
}

/// Errors returned by `canopy plugin dev`.
#[derive(Debug, thiserror::Error)]
pub enum PluginDevError {
    #[error("failed to locate plugin manifest: {0}")]
    ManifestNotFound(String),
    #[error("failed to locate NSH web runtime (nsh.js + nsh.wasm): {0}")]
    WebAssetsNotFound(String),
    #[error("invalid --config JSON: {0}")]
    InvalidConfig(String),
    #[error("invalid --seed fixture: {0}")]
    InvalidSeed(String),
    #[error(transparent)]
    Build(#[from] PluginBuildError),
    #[error("dev server error: {0}")]
    Server(#[source] anyhow::Error),
}

struct WatchedPlugin {
    is_root: bool,
    project_dir: PathBuf,
    manifest_path: PathBuf,
    last_snapshot: BTreeMap<PathBuf, SystemTime>,
    last_frontend: String,
    last_server: Option<String>,
}

/// Starts the local hot-reloading Canopy plugin dev workbench server.
pub async fn run_dev_sandbox(request: &DevRequest) -> Result<(), PluginDevError> {
    let cwd = std::env::current_dir().map_err(|err| PluginDevError::Server(err.into()))?;

    let (project_dir, manifest_path) = resolve_plugin_manifest(&cwd, request.dir.as_deref())?;

    let sdk_dir = request.plugin_sdk.as_ref().map(|path| {
        if path.is_absolute() {
            path.clone()
        } else {
            cwd.join(path)
        }
    });

    let web_assets_override = request.web_assets.as_ref().map(|path| {
        if path.is_absolute() {
            path.clone()
        } else {
            cwd.join(path)
        }
    });

    let web_assets = resolve_web_assets(&project_dir, web_assets_override.as_deref())?;
    let initial_config = parse_config_arg(request.config.as_deref())?;
    let seed = load_seed_arg(&cwd, request.seed.as_deref())?;

    let initial_bundle = bundle_project_in_memory(&manifest_path, sdk_dir.as_deref()).await?;
    let cache = Arc::new(SandboxPluginCache::new());

    let executor = Arc::new(QuickJsPluginExecutor::new(
        cache.clone(),
        QuickJsExecutorConfig {
            manifest_cache_capacity: None,
            ..QuickJsExecutorConfig::default()
        },
    ));

    if let Some(server_code) = &initial_bundle.server_code {
        cache.put_file(
            initial_bundle.name.clone(),
            PluginFilePath::server_module(),
            server_code.as_bytes().to_vec(),
        );
    }

    let sandbox = SandboxState::new(
        initial_bundle.name.clone(),
        initial_config,
        initial_bundle.frontend_code.clone(),
        initial_bundle.assets,
        seed,
    );

    let root_manifest = executor
        .describe(&cache.digest_for(&initial_bundle.name))
        .await
        .ok();

    sandbox.register_installed_plugin(
        initial_bundle.name.clone(),
        initial_bundle.version.clone(),
        initial_bundle.display_name.clone(),
        root_manifest
            .as_ref()
            .and_then(|d| d.value.description.clone())
            .or(initial_bundle.description.clone()),
        root_manifest
            .as_ref()
            .and_then(|d| d.value.config_schema.as_ref())
            .and_then(|s| serde_json::to_value(s).ok()),
    );

    let mut watched = vec![WatchedPlugin {
        is_root: true,
        last_snapshot: snapshot_mtimes(&project_dir),
        project_dir: project_dir.clone(),
        manifest_path: manifest_path.clone(),
        last_frontend: initial_bundle.frontend_code,
        last_server: initial_bundle.server_code,
    }];

    let mut child_labels = Vec::new();

    for child_arg in &request.children {
        let (child_dir, child_manifest) = resolve_plugin_manifest(&cwd, Some(child_arg.as_path()))?;
        let bundle = bundle_project_in_memory(&child_manifest, sdk_dir.as_deref()).await?;

        if let Some(server_code) = &bundle.server_code {
            cache.put_file(
                bundle.name.clone(),
                PluginFilePath::server_module(),
                server_code.as_bytes().to_vec(),
            );
        }

        sandbox.register_plugin_assets(
            bundle.name.clone(),
            bundle.frontend_code.clone(),
            bundle.assets,
        );

        let child_manifest_data = executor
            .describe(&cache.digest_for(&bundle.name))
            .await
            .ok();

        sandbox.register_installed_plugin(
            bundle.name.clone(),
            bundle.version.clone(),
            bundle.display_name.clone(),
            child_manifest_data
                .as_ref()
                .and_then(|d| d.value.description.clone())
                .or(bundle.description.clone()),
            child_manifest_data
                .as_ref()
                .and_then(|d| d.value.config_schema.as_ref())
                .and_then(|s| serde_json::to_value(s).ok()),
        );

        child_labels.push(format!("{}@{}", bundle.name, bundle.version));

        watched.push(WatchedPlugin {
            is_root: false,
            last_snapshot: snapshot_mtimes(&child_dir),
            project_dir: child_dir,
            manifest_path: child_manifest,
            last_frontend: bundle.frontend_code,
            last_server: bundle.server_code,
        });
    }

    let server_state = DevServerState {
        sandbox: Arc::clone(&sandbox),
        cache: Arc::clone(&cache),
        executor: Arc::clone(&executor),
        web_assets,
    };

    let watch_sdk = sdk_dir.clone();
    let watch_sandbox = Arc::clone(&sandbox);
    let watch_cache = Arc::clone(&cache);

    tokio::spawn(async move {
        watch_and_rebuild(watched, watch_sdk, watch_sandbox, watch_cache, executor).await;
    });

    let addr = SocketAddr::from(([127, 0, 0, 1], request.port));

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|err| PluginDevError::Server(err.into()))?;

    let bound = listener
        .local_addr()
        .map_err(|err| PluginDevError::Server(err.into()))?;

    println!(
        "Canopy Plugin Dev Workbench running for {}@{}",
        initial_bundle.name, initial_bundle.version
    );
    println!("  Workbench:   http://{bound}/");
    println!("  Frameless:   http://{bound}/?frameless=1");
    println!("  Control API: http://{bound}/__dev/status");
    println!("  Watching:    {}", project_dir.display());

    if !child_labels.is_empty() {
        println!("  Children:    {}", child_labels.join(", "));
    }

    axum::serve(listener, router(server_state))
        .await
        .map_err(|err| PluginDevError::Server(err.into()))
}

fn resolve_plugin_manifest(
    cwd: &Path,
    dir: Option<&Path>,
) -> Result<(PathBuf, PathBuf), PluginDevError> {
    let target = dir
        .map(|path| {
            if path.is_absolute() {
                path.to_path_buf()
            } else {
                cwd.join(path)
            }
        })
        .unwrap_or_else(|| cwd.to_path_buf());

    let manifest_path = if target.is_dir() {
        target.join("package.json")
    } else {
        target
    };

    if !manifest_path.is_file() {
        return Err(PluginDevError::ManifestNotFound(format!(
            "{} does not exist",
            manifest_path.display()
        )));
    }

    let project_dir = manifest_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    Ok((project_dir, manifest_path))
}

fn parse_config_arg(raw: Option<&str>) -> Result<JsonObject, PluginDevError> {
    let Some(raw) = raw else {
        return Ok(JsonObject::new());
    };

    let content = if Path::new(raw).is_file() {
        fs::read_to_string(raw).map_err(|err| PluginDevError::InvalidConfig(err.to_string()))?
    } else {
        raw.to_owned()
    };

    let value: serde_json::Value = serde_json::from_str(&content)
        .map_err(|err| PluginDevError::InvalidConfig(err.to_string()))?;

    match value {
        serde_json::Value::Object(map) => Ok(map),
        _ => Err(PluginDevError::InvalidConfig(
            "expected a JSON object".to_owned(),
        )),
    }
}

fn load_seed_arg(cwd: &Path, path: Option<&Path>) -> Result<Option<SandboxSeed>, PluginDevError> {
    let Some(path) = path else {
        return Ok(None);
    };

    let resolved = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };

    let raw = fs::read_to_string(&resolved).map_err(|err| {
        PluginDevError::InvalidSeed(format!("could not read {}: {err}", resolved.display()))
    })?;

    let seed: SandboxSeed = serde_json::from_str(&raw).map_err(|err| {
        PluginDevError::InvalidSeed(format!("invalid JSON in {}: {err}", resolved.display()))
    })?;

    Ok(Some(seed))
}

fn has_web_runtime(dir: &Path) -> bool {
    dir.join("nsh.js").is_file() && dir.join("nsh.wasm").is_file()
}

#[cfg_attr(feature = "embed-web-runtime", allow(unused_variables))]
fn resolve_web_assets(
    project_dir: &Path,
    assets_override: Option<&Path>,
) -> Result<WebRuntimeAssets, PluginDevError> {
    if let Some(dir) = assets_override {
        if has_web_runtime(dir) {
            return Ok(WebRuntimeAssets::Directory(dir.to_path_buf()));
        }

        return Err(PluginDevError::WebAssetsNotFound(format!(
            "expected nsh.js and nsh.wasm in {}",
            dir.display()
        )));
    }

    #[cfg(feature = "embed-web-runtime")]
    {
        static EMBEDDED_JS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/nsh.js"));
        static EMBEDDED_WASM_ZST: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/nsh.wasm.zst"));

        let wasm = zstd::stream::decode_all(EMBEDDED_WASM_ZST)
            .map_err(|err| PluginDevError::WebAssetsNotFound(err.to_string()))?;

        return Ok(WebRuntimeAssets::Embedded {
            js: EMBEDDED_JS,
            wasm: Arc::new(wasm),
        });
    }

    #[cfg(not(feature = "embed-web-runtime"))]
    {
        let cwd = std::env::current_dir().unwrap_or_default();

        for base in [project_dir, cwd.as_path()] {
            for ancestor in base.ancestors() {
                let candidate = ancestor.join("target/nsh-web");

                if has_web_runtime(&candidate) {
                    return Ok(WebRuntimeAssets::Directory(candidate));
                }
            }
        }

        Err(PluginDevError::WebAssetsNotFound(
            "build canopy-cli with `--features embed-web-runtime` or pass `--web-assets <dir>`"
                .to_owned(),
        ))
    }
}

fn snapshot_mtimes(project_dir: &Path) -> BTreeMap<PathBuf, SystemTime> {
    let mut map = BTreeMap::new();

    for entry in WalkDir::new(project_dir)
        .into_iter()
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy();
            !matches!(name.as_ref(), "node_modules" | "dist" | "target" | ".git")
        })
        .flatten()
    {
        if !entry.file_type().is_file() {
            continue;
        }

        if let Ok(meta) = entry.metadata()
            && let Ok(modified) = meta.modified()
        {
            map.insert(entry.into_path(), modified);
        }
    }

    map
}

async fn watch_and_rebuild(
    mut watched: Vec<WatchedPlugin>,
    sdk_override: Option<PathBuf>,
    sandbox: Arc<SandboxState>,
    cache: Arc<SandboxPluginCache>,
    executor: Arc<QuickJsPluginExecutor>,
) {
    let mut ticker = tokio::time::interval(WATCH_POLL_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        ticker.tick().await;

        for plugin in &mut watched {
            let current = snapshot_mtimes(&plugin.project_dir);

            if current == plugin.last_snapshot {
                continue;
            }

            plugin.last_snapshot = current;

            match bundle_project_in_memory(&plugin.manifest_path, sdk_override.as_deref()).await {
                Ok(bundle) => {
                    let frontend_changed = bundle.frontend_code != plugin.last_frontend;
                    let server_changed = bundle.server_code != plugin.last_server;

                    if plugin.is_root {
                        sandbox.update_root_plugin(bundle.name.clone());
                    }

                    if let Some(server_code) = &bundle.server_code {
                        cache.put_file(
                            bundle.name.clone(),
                            PluginFilePath::server_module(),
                            server_code.as_bytes().to_vec(),
                        );
                    }

                    sandbox.register_plugin_assets(
                        bundle.name.clone(),
                        bundle.frontend_code.clone(),
                        bundle.assets,
                    );

                    let manifest_data = executor
                        .describe(&cache.digest_for(&bundle.name))
                        .await
                        .ok();

                    sandbox.register_installed_plugin(
                        bundle.name.clone(),
                        bundle.version.clone(),
                        bundle.display_name.clone(),
                        manifest_data
                            .as_ref()
                            .and_then(|d| d.value.description.clone())
                            .or(bundle.description.clone()),
                        manifest_data
                            .as_ref()
                            .and_then(|d| d.value.config_schema.as_ref())
                            .and_then(|s| serde_json::to_value(s).ok()),
                    );

                    *sandbox.build_error.write().expect("build_error lock") = None;
                    *sandbox.last_built_at.write().expect("last_built_at lock") = Utc::now();

                    plugin.last_frontend = bundle.frontend_code;
                    plugin.last_server = bundle.server_code;

                    let _ = sandbox.ws_tx.send(DevWsMessage::BuildError { error: None });

                    if frontend_changed {
                        let next_gen = {
                            let mut generation =
                                sandbox.generation.write().expect("generation lock");
                            *generation += 1;
                            *generation
                        };

                        println!(
                            "[hot-reload] Frontend rebuilt for {}@{} (gen {next_gen})",
                            bundle.name, bundle.version
                        );

                        let _ = sandbox.ws_tx.send(DevWsMessage::Reload {
                            generation: next_gen,
                            target: "frontend".to_owned(),
                            plugin_name: Some(bundle.name.as_str().to_owned()),
                        });
                    } else if server_changed {
                        println!(
                            "[hot-reload] Server module swapped for {}@{} (state preserved)",
                            bundle.name, bundle.version
                        );
                    }
                }
                Err(err) => {
                    let message = err.to_string();
                    eprintln!("[hot-reload] Build error: {message}");

                    *sandbox.build_error.write().expect("build_error lock") = Some(message.clone());
                    sandbox.record_error("build", &message);

                    let _ = sandbox.ws_tx.send(DevWsMessage::BuildError {
                        error: Some(message),
                    });
                }
            }
        }
    }
}
