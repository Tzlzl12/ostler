//! Package a local SDK artifact and derive its sidecar from embedded Rust contracts.

use std::{fs, path::PathBuf};

use kernel::Manifest;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let (Some(input), Some(output), None) = (args.next(), args.next(), args.next()) else {
        return Err("usage: componentize <core.wasm> <output.component.wasm>".into());
    };
    let output = PathBuf::from(output);
    let module = fs::read(input)?;
    let manifest = Manifest::from_wasm(&module)?;
    let component = wit_component::ComponentEncoder::default()
        .module(&module)?
        .validate(true)
        .encode()?;
    if Manifest::from_wasm(&component)? != manifest {
        return Err("component encoding changed the embedded contract".into());
    }
    let text = toml::to_string(&manifest)?;
    if text.len() > 64 * 1024 {
        return Err("generated manifest exceeds directory package text limit".into());
    }
    let sidecar = output.with_extension("toml");
    if sidecar == output {
        return Err("component and generated manifest output paths must differ".into());
    }
    if let Some(parent) = output.parent().filter(|path| !path.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    // Both artifacts are validated before any output. This local build tool does
    // not promise an atomic two-file publish; distribute completed directories.
    fs::write(&output, component)?;
    fs::write(sidecar, text)?;
    Ok(())
}
