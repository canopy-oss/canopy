use std::{env, fs, path::PathBuf};

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let ui_dir = manifest_dir.join("ui");
    let entry = ui_dir.join("frontend.tsx");
    let sdk = manifest_dir.join("../canopy-plugin/ts");
    let nsh_json = manifest_dir.join("nsh.json");

    println!("cargo:rerun-if-changed={}", ui_dir.display());
    println!("cargo:rerun-if-changed={}", sdk.display());
    println!("cargo:rerun-if-changed={}", nsh_json.display());

    let bundle = nsh_bundler::bundle(&nsh_bundler::BundleOptions {
        entry,
        ui_sets: vec![
            nsh_base::registry().into(),
            nsh_longbridge::registry().into(),
        ],
        ..Default::default()
    })
    .unwrap_or_else(|error| panic!("failed to bundle canopy-host-nsh UI: {}", error.plain));

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));

    fs::write(out_dir.join("shell.js"), bundle.code).expect("write compiled shell.js");
}
