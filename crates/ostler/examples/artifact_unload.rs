//! Stop a guest, then explicitly release its compiled artifact to admit another package.

use std::path::Path;

use futures::executor::block_on;
use ostler::{Error, InstanceSpec, Kernel, Limits, ManagementError};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/packages");
    let mut kernel = Kernel::new(Limits {
        max_artifacts: 1,
        ..Limits::default()
    })?;

    let uppercase = kernel.register(packages.join("uppercase"))?;
    let artifact = uppercase.artifact();
    let activation = kernel.activate(vec![InstanceSpec::new("uppercase", artifact)])?;
    block_on(kernel.drive());
    let instance = block_on(activation.wait())?[0];
    println!("[1] Registered and started uppercase with one artifact slot");

    match kernel.unload_artifact(artifact) {
        Err(Error::ArtifactInUse { instances, .. }) if instances == [instance] => {
            println!("[2] A running instance prevents unload: {instances:?}");
        }
        Err(error) => return Err(error.into()),
        Ok(()) => return Err("unexpectedly unloaded an artifact in use".into()),
    }

    let stop = kernel.stop(instance)?;
    block_on(kernel.drive());
    block_on(stop.wait())?;
    let greeter = packages.join("greeter");
    match kernel.register(&greeter) {
        Err(ManagementError::Kernel(Error::ResourceLimit(resource))) if resource == "artifacts" => {
            println!("[3] Uppercase stopped, but greeter still cannot take the artifact slot");
        }
        Err(error) => return Err(error.into()),
        Ok(_) => return Err("stopping unexpectedly released the artifact slot".into()),
    }

    kernel.unload_artifact(artifact)?;
    let registered = kernel.register(&greeter)?;
    println!(
        "[4] Unloaded uppercase; registered {}@{} in the same kernel",
        registered.manifest().id,
        registered.manifest().version,
    );
    // Registration does not start greeter, which would also need uppercase.
    Ok(())
}
