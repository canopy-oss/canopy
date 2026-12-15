use std::{env, fs, path::PathBuf};

use progenitor::{GenerationSettings, Generator, TypePatch};
use serde_json::Value;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=../openapi.json");

    let mut document: Value = serde_json::from_str(include_str!("../openapi.json"))?;

    assert_eq!(document["openapi"], "3.1.0");

    document["openapi"] = "3.0.3".into();

    let spec = serde_json::from_value(document)?;
    let mut settings = GenerationSettings::default();

    settings.with_patch(
        "PluginInstance",
        TypePatch::default().with_derive("PartialEq"),
    );

    let generator = Generator::build(&settings, &spec)?;
    let code = syn::parse2(generator.generate_sdk().into_stream())?;
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("client.rs");

    fs::write(output, prettyplease::unparse(&code))?;

    Ok(())
}
