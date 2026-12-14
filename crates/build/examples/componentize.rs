//! Build a component from an SDK core module and publish it to a fresh path.
//! Usage: componentize <core.wasm> <component.wasm>
use ostler_build::{
    BuildOptions, componentize,
    files::{SourceReader, publish_component},
};
use std::{env, error::Error};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let (Some(core), Some(output), None) = (args.next(), args.next(), args.next()) else {
        return Err("expected a core module path and a new component path".into());
    };
    let options = BuildOptions::default();
    let component =
        SourceReader::default().with_component(core, |bytes| componentize(bytes, &options))??;
    publish_component(output, &component)?;
    Ok(())
}
