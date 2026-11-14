//! A host-owned CLI adapter for the library's directory-package build API.

use ostler::{CollectionLimits, PluginPackager, build_collection_index};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let (Some(input), Some(output), None) = (args.next(), args.next(), args.next()) else {
        return Err("usage: componentize <core.wasm> <package-directory>".into());
    };
    let package = PluginPackager::default().package(input, output)?;
    let index = build_collection_index(
        package.directory(),
        [std::path::PathBuf::from(".")],
        &CollectionLimits::default(),
    )?;
    std::fs::write(package.directory().join("collection.toml"), index)?;
    println!("{}", package.directory().display());
    Ok(())
}
