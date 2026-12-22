use std::{fs, path::Path};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));

    fs::write(
        crate_dir.join("ts/generated.ts"),
        canopy_plugin::codegen::render_typescript(),
    )?;

    let types_dir = crate_dir.join("types");

    if types_dir.exists() {
        fs::remove_dir_all(&types_dir)?;
    }

    let sets = vec![
        nsh_base::registry().into(),
        nsh_longbridge::registry().into(),
    ];

    let mut definitions = nsh_js::type_definitions(&sets);
    definitions.extend(nsh_bundler::type_definitions());

    let tokens = nsh_base::Theme::default().into_tokens();

    definitions.push((
        "nsh/tokens.d.ts".to_owned(),
        nsh_bundler::tokens_declaration(&tokens),
    ));

    for (rel_path, contents) in definitions {
        let dest = types_dir.join(rel_path);

        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }

        fs::write(dest, contents)?;
    }

    Ok(())
}
