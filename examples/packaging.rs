//! Publish one real core Wasm module and handle a refused overwrite via public APIs.

use std::path::PathBuf;

use ostler::{Limits, PackagingError, PluginPackager};

const USAGE: &str = "usage: packaging <core.wasm> <new-package-directory>";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let input = PathBuf::from(args.next().ok_or(USAGE)?);
    let directory = PathBuf::from(args.next().ok_or(USAGE)?);
    if args.next().is_some() {
        return Err(USAGE.into());
    }

    eprintln!("[1] Configure the encoded component size budget");
    let limits = Limits::default();
    let packager = PluginPackager {
        max_component_bytes: limits.max_component_bytes,
    };
    // Match the intended host's limit without creating a Kernel. This does not
    // bound input reads or encoder CPU/memory, and does not validate runtime ABI.
    eprintln!("    max_component_bytes: {}", packager.max_component_bytes);

    eprintln!("[2] Publish {input:?} into a new directory: {directory:?}");
    // The library prepares both files before committing the directory. Any
    // error here is a real failure, including an already occupied destination.
    let package = packager.package(&input, &directory)?;

    eprintln!("[3] Inspect the returned package, without registering or running it");
    let manifest = package.manifest();
    eprintln!("    id: {:?}, version: {}", manifest.id, manifest.version);
    eprintln!("    directory: {:?}", package.directory());

    eprintln!("[4] Handle a second publication to the same destination");
    match packager.package(&input, package.directory()) {
        Err(PackagingError::TargetExists { path, .. }) => {
            // The caller can choose a different directory for the next version;
            // it must not delete or overwrite this package to hide the error.
            eprintln!("    TargetExists: {path:?}; the published package is unchanged");
        }
        Err(error) => return Err(error.into()),
        Ok(_) => return Err("unexpectedly replaced an existing package".into()),
    }

    // The output belongs to the caller, not a temporary-directory destructor.
    // Debug formatting escapes terminal control characters in the path.
    println!("{:?}", package.directory());
    Ok(())
}
