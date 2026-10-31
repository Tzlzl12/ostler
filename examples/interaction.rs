//! Assemble declared dependencies without hardcoding a provider binding.

use std::{collections::BTreeMap, fs, path::PathBuf};

use futures::executor::block_on;
use kernel::{AssemblyRequest, InstanceSpec, Kernel, Limits, Manifest};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut args = std::env::args_os().skip(1);
    let components = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target/example-plugins"));
    if args.next().is_some() {
        return Err("usage: interaction [components-directory]".into());
    }

    let mut kernel = Kernel::new(Limits::default())?;
    let uppercase_manifest = Manifest::parse(&fs::read_to_string(
        root.join("examples/plugins/uppercase/plugin.toml"),
    )?)?;
    let uppercase = kernel.install(
        uppercase_manifest,
        &fs::read(components.join("uppercase.component.wasm"))?,
    )?;
    let greeter_manifest = Manifest::parse(&fs::read_to_string(
        root.join("examples/plugins/greeter/plugin.toml"),
    )?)?;
    let greeter = kernel.install(
        greeter_manifest,
        &fs::read(components.join("greeter.component.wasm"))?,
    )?;

    // These are authorized candidates, not hand-written dependency edges. The
    // manifests determine which capability greeter needs and who can provide it.
    let plan = kernel.assemble(
        AssemblyRequest::new(["greeter"])
            .allow_start(InstanceSpec::new("greeter", greeter))
            .allow_start(InstanceSpec::new("uppercase", uppercase)),
    )?;
    let names: Vec<_> = plan.starts().iter().map(|spec| spec.name.clone()).collect();
    let cleanup_order: Vec<_> = plan.initialization_order().iter().rev().cloned().collect();
    let activation = kernel.activate(plan.into_specs())?;
    block_on(kernel.drive());
    // Result IDs follow starts(), while cleanup reverses initialization order.
    let instances: BTreeMap<_, _> = names
        .into_iter()
        .zip(block_on(activation.wait())?)
        .collect();
    let greeter_id = instances["greeter"];

    let response = (|| -> kernel::Result<Vec<u8>> {
        let capability = kernel.capability(greeter_id, "example:greeter")?;
        let call = kernel.submit(&capability, "greet", b"Ada".to_vec())?;
        block_on(kernel.drive());
        block_on(call.wait())
    })();

    // Attempt both cleanups even after a failed call or a cleanup error.
    // Consumers must stop before providers; stop does not cascade.
    let mut cleanup_error = None;
    for name in cleanup_order {
        let id = instances[&name];
        let stopped = match kernel.stop(id) {
            Ok(stop) => {
                block_on(kernel.drive());
                block_on(stop.wait())
            }
            Err(error) => Err(error),
        };
        if let Err(error) = stopped {
            eprintln!("cleanup failed for {id:?}: {error:?}");
            cleanup_error.get_or_insert(error);
        }
    }
    let response = response?;
    if let Some(error) = cleanup_error {
        return Err(error.into());
    }
    println!("{}", String::from_utf8(response)?);
    Ok(())
}
