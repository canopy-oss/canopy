fn main() -> anyhow::Result<()> {
    let document = canopy_server::openapi::document();

    println!("{}", serde_json::to_string_pretty(&document)?);

    Ok(())
}
