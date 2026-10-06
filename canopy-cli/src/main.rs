use clap::Parser;

fn main() {
    if let Err(error) = canopy_cli::run(canopy_cli::Cli::parse()) {
        eprintln!("error: {error:#}");
        std::process::exit(1);
    }
}
