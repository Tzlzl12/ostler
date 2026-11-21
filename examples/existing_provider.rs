//! Reuse a running formatter without transferring responsibility for stopping it.

use std::{error::Error, path::Path};

use futures::executor::block_on;
use ostler::{
    ArtifactId, AssemblyRequest, BehaviorPolicy, InstanceId, InstanceSpec, Kernel, Limits,
};

fn main() -> Result<(), Box<dyn Error>> {
    let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/packages");
    let policy = BehaviorPolicy::default().allow_package_loading();
    let mut kernel = Kernel::with_policy(Limits::default(), policy)?;
    let uppercase = kernel.register(packages.join("uppercase"))?.artifact();
    let greeter = kernel.register(packages.join("greeter"))?.artifact();

    block_on(async {
        let start = kernel.activate(vec![InstanceSpec::new("formatter", uppercase)])?;
        kernel.drive().await;
        let formatter = start.wait().await?[0];
        println!("Owner started formatter: {formatter:?}");

        // The owner still stops formatter if the consumer cannot start or its call fails.
        let result = use_formatter(&mut kernel, formatter, greeter).await;
        let stop = kernel.stop(formatter)?;
        kernel.drive().await;
        stop.wait().await?;
        println!("Owner stopped formatter");
        result
    })
}

async fn use_formatter(
    kernel: &mut Kernel, formatter: InstanceId, greeter: ArtifactId,
) -> Result<(), Box<dyn Error>> {
    // Authorize this instance ID in the Kernel, then offer it to this request only.
    kernel.grant_existing(formatter)?;
    let request = AssemblyRequest::new(["greeter"])
        .allow_start(InstanceSpec::new("greeter", greeter))
        .allow_existing(formatter);
    let plan = kernel.assemble(request)?;
    for start in plan.starts() {
        println!("Plan starts: {}", start.name);
    }
    println!("Plan reuses: {:?}", plan.reused());

    let start = kernel.prepare_activation(plan)?;
    kernel.drive().await;
    let batch = start.wait().await?;
    let greeting = async {
        let greeter = batch.instance("greeter").ok_or("missing greeter in receipt")?;
        Ok::<_, Box<dyn Error>>(call(kernel, greeter, "example:greeter", "greet", b"Ada").await?)
    }
    .await;
    for stopped in kernel.stop_batch(&batch).await.results {
        stopped.result?;
        println!("Batch stopped: {}", stopped.name);
    }
    println!("Greeter replied: {}", std::str::from_utf8(&greeting?)?);

    let reply = call(kernel, formatter, "example:uppercase", "convert", b"hello").await?;
    println!("Original formatter still replies: {}", std::str::from_utf8(&reply)?);
    Ok(())
}

async fn call(
    kernel: &mut Kernel, id: InstanceId, capability: &str, method: &str, payload: &[u8],
) -> ostler::Result<Vec<u8>> {
    let handle = kernel.capability(id, capability)?;
    let op = kernel.submit(&handle, method, payload.to_vec())?;
    kernel.drive().await;
    op.wait().await
}
