//! Read a delivered component and explicitly install, activate, call, and stop it.

use std::{fs, path::PathBuf};

use futures::executor::block_on;
use ostler::{InstanceSpec, Kernel, Limits, Manifest};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut args = std::env::args_os().skip(1);
    let package = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("examples/packages/uppercase"));
    if args.next().is_some() {
        return Err("usage: minimal [package-directory]".into());
    }

    eprintln!("[1] Read the delivered component: {package:?}");
    let component = fs::read(package.join("plugin.wasm"))?;
    let manifest = Manifest::from_wasm(&component)?;
    let mut kernel = Kernel::new(Limits::default())?;
    eprintln!("[2] Install and compile the component (no guest execution)");
    let artifact = kernel.install(manifest, &component)?;

    eprintln!("[3] Queue activation, drive, then wait for readiness");
    let activation = kernel.activate(vec![InstanceSpec::new("uppercase", artifact)])?;
    // Waiting alone would not advance the library: the application drives it.
    block_on(kernel.drive());
    // Activation failure attempts rollback and reports cleanup errors itself.
    let id = block_on(activation.wait())?[0];

    eprintln!("[4] Submit convert, drive, then wait");
    // Keep the call result until cleanup, including local admission failures.
    let response = (|| -> ostler::Result<Vec<u8>> {
        let capability = kernel.capability(id, "example:uppercase")?;
        let call = kernel.submit(&capability, "convert", b"hello".to_vec())?;
        block_on(kernel.drive());
        block_on(call.wait())
    })();
    eprintln!("[5] Stop explicitly, including after call failure");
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
