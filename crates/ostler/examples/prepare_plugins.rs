//! Maintainer-only packaging of the two example plugins; ordinary examples never run this.

use std::{fs, io::Write, path::PathBuf};

use ostler::{CollectionLimits, PluginPackager, build_collection_index};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let input = PathBuf::from(
        args.next()
            .ok_or("usage: prepare_plugins <core-output-directory> <new-delivery-root>")?,
    );
    let destination = PathBuf::from(
        args.next()
            .ok_or("usage: prepare_plugins <core-output-directory> <new-delivery-root>")?,
    );
    if args.next().is_some() {
        return Err("usage: prepare_plugins <core-output-directory> <new-delivery-root>".into());
    }
    if let Some(parent) = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    fs::create_dir(&destination)?;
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
    let mut index_file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&index_path)?;
    index_file.write_all(index.as_bytes())?;
    drop(index_file);
    println!("{}", index_path.display());
    Ok(())
}
