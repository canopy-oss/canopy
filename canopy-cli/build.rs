fn main() {
    #[cfg(feature = "embed-web-runtime")]
    embed_web_runtime();
}

#[cfg(feature = "embed-web-runtime")]
fn embed_web_runtime() {
    use std::{env, fs, path::PathBuf, process::Command};

    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir.parent().expect("workspace root");
    let runtime_dir = workspace_root.join("canopy-app-web/runtime");
    let runtime_manifest = runtime_dir.join("Cargo.toml");

    println!("cargo:rerun-if-changed={}", runtime_manifest.display());
    println!(
        "cargo:rerun-if-changed={}",
        runtime_dir.join("Cargo.lock").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        runtime_dir.join("src").display()
    );

    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut build = Command::new(&cargo);

    build
        .arg("build")
        .arg("--manifest-path")
        .arg(&runtime_manifest)
        .arg("--target")
        .arg("wasm32-unknown-unknown")
        .arg("--config")
        .arg(r#"target.wasm32-unknown-unknown.rustflags=["-C", "link-arg=-zstack-size=8388608", "--cfg", "getrandom_backend=\"custom\""]"#)
        .arg("--release");

    // Clear Cargo's outer build-script environment overrides that would interfere with cross-compilation.
    for key in [
        "CARGO_ENCODED_RUSTFLAGS",
        "RUSTFLAGS",
        "CARGO_TARGET_DIR",
        "RUSTC_WORKSPACE_WRAPPER",
    ] {
        build.env_remove(key);
    }

    if cfg!(target_os = "macos")
        && env::var_os("AR_wasm32_unknown_unknown").is_none()
        && let Some(llvm_ar) = find_rustup_llvm_ar()
    {
        build.env("AR_wasm32_unknown_unknown", llvm_ar);
    }

    let status = build
        .status()
        .expect("failed to invoke cargo build for canopy-app-web/runtime");

    assert!(
        status.success(),
        "building canopy-app-web/runtime for wasm32-unknown-unknown failed"
    );

    let wasm_path =
        runtime_dir.join("target/wasm32-unknown-unknown/release/canopy_app_web_runtime.wasm");

    let wasm_bytes = fs::read(&wasm_path).unwrap_or_else(|err| {
        panic!(
            "failed to read compiled wasm at {}: {err}",
            wasm_path.display()
        )
    });

    let js_path = locate_nsh_web_js(&cargo, &runtime_manifest);

    println!("cargo:rerun-if-changed={}", js_path.display());

    let js_bytes = fs::read(&js_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", js_path.display()));

    let compressed_wasm =
        zstd::stream::encode_all(wasm_bytes.as_slice(), 3).expect("compress nsh.wasm with zstd");

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));

    fs::write(out_dir.join("nsh.js"), js_bytes).expect("write embedded nsh.js");
    fs::write(out_dir.join("nsh.wasm.zst"), compressed_wasm).expect("write embedded nsh.wasm.zst");
}

#[cfg(feature = "embed-web-runtime")]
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

#[cfg(feature = "embed-web-runtime")]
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
