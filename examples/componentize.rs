//! A host-owned CLI adapter for the library's directory-package build API.

use ostler::PluginPackager;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let (Some(input), Some(output), None) = (args.next(), args.next(), args.next()) else {
        return Err("usage: componentize <core.wasm> <package-directory>".into());
    };
    let package = PluginPackager::default().package(input, output)?;
    println!("{}", package.directory().display());
    Ok(())
}
