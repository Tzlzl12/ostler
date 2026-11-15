//! Maintainer-only packaging of the two example plugins; ordinary examples never run this.

use std::path::PathBuf;

use ostler::{CollectionLimits, PluginPackager, build_collection_index};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let input = PathBuf::from(
        args.next()
            .ok_or("usage: prepare_plugins <core-output-directory>")?,
    );
    if args.next().is_some() {
        return Err("usage: prepare_plugins <core-output-directory>".into());
    }
    let destination = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/packages");
    let packager = PluginPackager::default();
    for (name, filename) in [
        ("uppercase", "example_uppercase.wasm"),
        ("greeter", "example_greeter.wasm"),
    ] {
        packager.package(input.join(filename), destination.join(name))?;
    }
    let index = build_collection_index(
        &destination,
        ["uppercase", "greeter"],
        &CollectionLimits::default(),
    )?;
    let index_path = destination.join("plugins.toml");
    std::fs::write(&index_path, index)?;
    println!("{}", index_path.display());
    Ok(())
}
