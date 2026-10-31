//! Load one independently compiled plugin and explicitly close its instance.

use std::{fs, path::PathBuf};

use futures::executor::block_on;
use kernel::{InstanceSpec, Kernel, Limits, Manifest};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut args = std::env::args_os().skip(1);
    let components = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target/example-plugins"));
    if args.next().is_some() {
        return Err("usage: minimal [components-directory]".into());
    }

    let manifest = Manifest::parse(&fs::read_to_string(
        root.join("examples/plugins/uppercase/plugin.toml"),
    )?)?;
    let component = fs::read(components.join("uppercase.component.wasm"))?;
    let mut kernel = Kernel::new(Limits::default())?;
    let artifact = kernel.install(manifest, &component)?;

    let activation = kernel.activate(vec![InstanceSpec::new("uppercase", artifact)])?;
    // Waiting alone would not advance the library: the application drives it.
    block_on(kernel.drive());
    let id = block_on(activation.wait())?[0];

    // Keep the call result until cleanup, including local admission failures.
    let response = (|| -> kernel::Result<Vec<u8>> {
        let capability = kernel.capability(id, "example:uppercase")?;
        let call = kernel.submit(&capability, "convert", b"hello".to_vec())?;
        block_on(kernel.drive());
        block_on(call.wait())
    })();
    let stopped = match kernel.stop(id) {
        Ok(stop) => {
            block_on(kernel.drive());
            block_on(stop.wait())
        }
        Err(error) => Err(error),
    };
    if let Err(error) = &stopped {
        eprintln!("uppercase cleanup failed: {error:?}");
    }
    let response = response?;
    stopped?;
    println!("{}", String::from_utf8(response)?);
    Ok(())
}
