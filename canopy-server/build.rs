fn main() {
    #[cfg(feature = "web")]
    build_and_embed_web_assets();
}

#[cfg(feature = "web")]
fn build_and_embed_web_assets() {
    use std::{env, fs, path::PathBuf, process::Command};

    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir.parent().expect("workspace root");
    let runtime_dir = workspace_root.join("canopy-app-web/runtime");
    let runtime_manifest = runtime_dir.join("Cargo.toml");
    let bridge_dir = workspace_root.join("canopy-app-web/bridge");
    let bridge_target_dir = bridge_dir.join("target");

    println!("cargo:rerun-if-changed={}", runtime_manifest.display());
    println!(
        "cargo:rerun-if-changed={}",
        runtime_dir.join("Cargo.lock").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        runtime_dir.join("src").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        bridge_dir.join("Cargo.toml").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        bridge_dir.join("src").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        workspace_root.join("canopy-app-web/index.html").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        workspace_root.join("canopy-host-nsh/Cargo.toml").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        workspace_root.join("canopy-host-nsh/src").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        workspace_root.join("canopy-host-nsh/themes").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        workspace_root.join("canopy-host-nsh/ui").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        workspace_root.join("canopy-protocol/src").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        workspace_root.join("canopy-api-client/src").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        workspace_root.join("canopy-client/src").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        workspace_root.join("canopy-live-crdt/src").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        workspace_root.join("canopy-plugin/src").display()
    );

    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let llvm_ar = if cfg!(target_os = "macos") && env::var_os("AR_wasm32_unknown_unknown").is_none()
    {
        find_rustup_llvm_ar()
    } else {
        None
    };

    // 1. Build canopy-app-web/runtime -> nsh.wasm.
    let mut runtime_build = Command::new(&cargo);

    runtime_build
        .arg("build")
        .arg("--manifest-path")
        .arg(&runtime_manifest)
        .arg("--target")
        .arg("wasm32-unknown-unknown")
        .arg("--config")
        .arg(r#"target.wasm32-unknown-unknown.rustflags=["-C", "link-arg=-zstack-size=8388608", "--cfg", "getrandom_backend=\"custom\""]"#)
        .arg("--release");

    clear_outer_cargo_env(&mut runtime_build);

    if let Some(ref ar) = llvm_ar {
        runtime_build.env("AR_wasm32_unknown_unknown", ar);
    }

    let status = runtime_build
        .status()
        .expect("failed to invoke cargo build for canopy-app-web/runtime");

    assert!(
        status.success(),
        "building canopy-app-web/runtime for wasm32-unknown-unknown failed"
    );

    let nsh_wasm_path =
        runtime_dir.join("target/wasm32-unknown-unknown/release/canopy_app_web_runtime.wasm");
    let nsh_wasm_bytes = fs::read(&nsh_wasm_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", nsh_wasm_path.display()));

    let nsh_js_path = locate_nsh_web_js(&cargo, &runtime_manifest);
    println!("cargo:rerun-if-changed={}", nsh_js_path.display());

    let nsh_js_bytes = fs::read(&nsh_js_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", nsh_js_path.display()));

    // 2. Build canopy-app-web/bridge -> wasm-bindgen JS + wasm.
    let mut bridge_build = Command::new(&cargo);

    bridge_build
        .current_dir(workspace_root)
        .arg("build")
        .arg("-p")
        .arg("canopy-app-web-bridge")
        .arg("--target")
        .arg("wasm32-unknown-unknown")
        .arg("--target-dir")
        .arg(&bridge_target_dir)
        .arg("--release");

    clear_outer_cargo_env(&mut bridge_build);

    if let Some(ref ar) = llvm_ar {
        bridge_build.env("AR_wasm32_unknown_unknown", ar);
    }

    let status = bridge_build
        .status()
        .expect("failed to invoke cargo build for canopy-app-web-bridge");

    assert!(
        status.success(),
        "building canopy-app-web-bridge for wasm32-unknown-unknown failed"
    );

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let bindgen_out = out_dir.join("bindgen");
    fs::create_dir_all(&bindgen_out).expect("create bindgen out dir");

    let bridge_wasm_in =
        bridge_target_dir.join("wasm32-unknown-unknown/release/canopy_app_web_bridge.wasm");

    let bindgen_status = Command::new("wasm-bindgen")
        .args(["--target", "web", "--out-dir"])
        .arg(&bindgen_out)
        .arg(&bridge_wasm_in)
        .status()
        .expect("failed to invoke wasm-bindgen (install with `cargo install wasm-bindgen-cli`)");

    assert!(bindgen_status.success(), "wasm-bindgen failed");

    let bridge_js_bytes = fs::read(bindgen_out.join("canopy_app_web_bridge.js"))
        .expect("read generated canopy_app_web_bridge.js");
    let bridge_wasm_bytes = fs::read(bindgen_out.join("canopy_app_web_bridge_bg.wasm"))
        .expect("read generated canopy_app_web_bridge_bg.wasm");

    let nsh_wasm_zst = zstd::stream::encode_all(nsh_wasm_bytes.as_slice(), 3)
        .expect("compress nsh.wasm with zstd");
    let bridge_wasm_zst = zstd::stream::encode_all(bridge_wasm_bytes.as_slice(), 3)
        .expect("compress canopy_app_web_bridge_bg.wasm with zstd");

    fs::write(out_dir.join("nsh.js"), nsh_js_bytes).expect("write nsh.js");
    fs::write(out_dir.join("nsh.wasm.zst"), nsh_wasm_zst).expect("write nsh.wasm.zst");
    fs::write(out_dir.join("canopy_app_web_bridge.js"), bridge_js_bytes)
        .expect("write canopy_app_web_bridge.js");
    fs::write(
        out_dir.join("canopy_app_web_bridge_bg.wasm.zst"),
        bridge_wasm_zst,
    )
    .expect("write canopy_app_web_bridge_bg.wasm.zst");
}

#[cfg(feature = "web")]
fn clear_outer_cargo_env(cmd: &mut std::process::Command) {
    for key in ["CARGO_ENCODED_RUSTFLAGS", "RUSTFLAGS", "CARGO_TARGET_DIR"] {
        cmd.env_remove(key);
    }
}

#[cfg(feature = "web")]
fn find_rustup_llvm_ar() -> Option<std::path::PathBuf> {
    use std::{path::PathBuf, process::Command};

    let sysroot_out = Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .ok()?;
    let sysroot = String::from_utf8(sysroot_out.stdout)
        .ok()?
        .trim()
        .to_owned();

    let version_out = Command::new("rustc").arg("-vV").output().ok()?;
    let version = String::from_utf8(version_out.stdout).ok()?;
    let host = version
        .lines()
        .find_map(|line| line.strip_prefix("host:"))?
        .trim();

    let candidate = PathBuf::from(sysroot)
        .join("lib/rustlib")
        .join(host)
        .join("bin/llvm-ar");

    candidate.is_file().then_some(candidate)
}

#[cfg(feature = "web")]
fn locate_nsh_web_js(
    cargo: &std::ffi::OsStr,
    runtime_manifest: &std::path::Path,
) -> std::path::PathBuf {
    use std::{path::PathBuf, process::Command};

    let output = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--manifest-path"])
        .arg(runtime_manifest)
        .output()
        .expect("failed to run cargo metadata for canopy-app-web/runtime");

    assert!(
        output.status.success(),
        "cargo metadata failed for canopy-app-web/runtime"
    );

    let metadata: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("parse cargo metadata JSON");

    let packages = metadata["packages"]
        .as_array()
        .expect("cargo metadata packages array");

    for pkg in packages {
        if pkg["name"].as_str() == Some("nsh-platform-web-canopy")
            && let Some(manifest_path) = pkg["manifest_path"].as_str()
        {
            return PathBuf::from(manifest_path)
                .parent()
                .expect("nsh-platform-web-canopy crate dir")
                .join("web/nsh.js");
        }
    }

    panic!("nsh-platform-web-canopy not found in canopy-app-web/runtime cargo metadata");
}
