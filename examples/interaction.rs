//! Bind two plugins without teaching the kernel their business protocol.

use std::{fs, path::PathBuf};

use futures::executor::block_on;
use kernel::{BindingTarget, InstanceSpec, Kernel, Limits, Manifest};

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

    // Deliberately list the consumer first: dependencies determine init order.
    let activation = kernel.activate(vec![
        InstanceSpec::new("greeter", greeter)
            .bind("uppercase", BindingTarget::Batch("uppercase".into())),
        InstanceSpec::new("uppercase", uppercase),
    ])?;
    block_on(kernel.drive());
    // IDs are returned in input order, not initialization order.
    let ids = block_on(activation.wait())?;
    let (greeter_id, uppercase_id) = (ids[0], ids[1]);

    let response = (|| -> kernel::Result<Vec<u8>> {
        let capability = kernel.capability(greeter_id, "example:greeter")?;
        let call = kernel.submit(&capability, "greet", b"Ada".to_vec())?;
        block_on(kernel.drive());
        block_on(call.wait())
    })();

    // Attempt both cleanups even after a failed call or a cleanup error.
    // Consumers must stop before providers; stop does not cascade.
    let mut cleanup_error = None;
    for id in [greeter_id, uppercase_id] {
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
