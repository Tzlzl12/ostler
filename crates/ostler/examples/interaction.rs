//! Show each library stage; the no-argument invocation selects the bundled demo.

#[path = "support/logging.rs"]
mod logging;

use std::{
    io::{self, Write},
    path::PathBuf,
};

use futures::executor::block_on;
use ostler::{ActivationSite, CollectionLimits, Error, Kernel, PluginCollection, RuntimeConfig};

const USAGE: &str =
    "usage: interaction [--low-memory | <runtime.toml> <instance> <capability> <method> [UTF-8 payload]]";

fn main() {
    if let Err(error) = run() {
        report_error(error.as_ref());
        std::process::exit(1);
    }
}

fn report_error(error: &(dyn std::error::Error + 'static)) {
    let Some(Error::ActivationFailed { at, cause, cleanup }) = error.downcast_ref::<Error>() else {
        eprintln!("{}", error.to_string().escape_debug());
        return;
    };
    match at {
        ActivationSite::Instantiate(instance) => {
            eprintln!("Instantiation failed for {:?} ({:?})", instance.name, instance.id);
        }
        ActivationSite::Init(instance) => {
            eprintln!("Initialization failed for {:?} ({:?})", instance.name, instance.id);
        }
        ActivationSite::Publish => eprintln!("Publication failed for the batch"),
    }
    eprintln!("Cause: {}", cause.to_string().escape_debug());
    eprintln!("Rollback cleanup failures: {}", cleanup.len());
    for failure in cleanup {
        eprintln!(
            "    {:?} ({:?}): {}",
            failure.instance.name, failure.instance.id, failure.error.to_string().escape_debug()
        );
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    let low_memory = first.as_deref() == Some(std::ffi::OsStr::new("--low-memory")) && args.len() == 0;
    let (config_path, instance, capability, method, payload) = if let Some(path) = first.filter(|_| !low_memory) {
        let mut text_arg = || -> Result<String, Box<dyn std::error::Error>> {
            args.next()
                .ok_or(USAGE)?
                .into_string()
                .map_err(|_| "call arguments must be UTF-8".into())
        };
        let instance = text_arg()?;
        let capability = text_arg()?;
        let method = text_arg()?;
        let payload = args
            .next()
            .map(|arg| arg.into_string())
            .transpose()
            .map_err(|_| "payload must be UTF-8")?
            .unwrap_or_default();
        if args.next().is_some() {
            return Err(USAGE.into());
        }
        (PathBuf::from(path), instance, capability, method, payload)
    } else {
        (
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/runtime.toml"),
            "welcome".into(),
            "example:greeter".into(),
            "greet".into(),
            "Ada".into(),
        )
    };
    logging::init()?;

    // These explicit reads are host IO, not IO hidden inside Builder::prepare.
    eprintln!("[1] Read runtime configuration: {config_path:?}");
    let config = RuntimeConfig::read(config_path)?;

    eprintln!("[2] Resolve runtime limits and create the Kernel");
    let mut limits = config.resolve_limits()?;
    if low_memory {
        limits.memory_bytes = 1;
        eprintln!("    demo limit: 1 byte per guest linear memory");
    }
    // Parsed during compilation; the policy file is not read at runtime.
    let policy = ostler::behavior_policy!("examples/host-policy.toml");
    let mut kernel = Kernel::with_policy(limits, policy)?;

    eprintln!("[3] Read collection indexes (declarations only, no component compilation)");
    let collection_limits = CollectionLimits::default();
    let collections = config
        .collections
        .iter()
        .map(|path| PluginCollection::read(path, &collection_limits))
        .collect::<Result<Vec<_>, _>>()?;

    eprintln!("[4] Convert configuration and collection snapshots to an AssemblyRequest");
    let request = config.assembly_request(&kernel, &collections)?;

    eprintln!("[5] Assemble and inspect the plan (no IO or guest execution)");
    let plan = kernel.assemble(request)?;
    eprintln!("    roots: {:?}", plan.roots());
    for candidate in plan.starts() {
        eprintln!(
            "    start {:?}, bindings: {:?}",
            candidate.name, candidate.bindings
        );
    }
    eprintln!(
        "    initialization order: {:?}",
        plan.initialization_order()
    );
    eprintln!("    reused: {:?}", plan.reused());

    eprintln!("[6] Prepare selected packages: read, verify, compile, then queue activation");
    let startup = kernel.prepare_activation(plan)?;

    block_on(async {
        eprintln!("[7] Drive activation, then wait for readiness");
        kernel.drive().await;
        // Initialization failure already attempts batch rollback inside the Kernel;
        // its error includes any cleanup failures. There is no successful receipt.
        let enabled = startup.wait().await?;

        eprintln!("[8] Submit the business call, drive, then wait");
        // Save all call errors, including local admission errors, until after stop.
        let response: Result<Vec<u8>, Box<dyn std::error::Error>> = async {
            let id = enabled
                .instance(&instance)
                .ok_or("call instance was not started by this request")?;
            let handle = kernel.capability(id, &capability)?;
            let operation = kernel.submit(&handle, &method, payload.into_bytes())?;
            kernel.drive().await;
            Ok(operation.wait().await?)
        }
        .await;

        eprintln!("[9] Stop this batch in reverse initialization order, even after call failure");
        let stopped = kernel.stop_batch(&enabled).await;
        for entry in &stopped.results {
            if let Err(error) = &entry.result {
                eprintln!(
                    "{}",
                    format!("cleanup failed for {}: {}", entry.name, error).escape_debug()
                );
            }
        }
        let response = response?;
        if !stopped.is_success() {
            return Err("some plugins could not be stopped".into());
        }
        // Keep the business byte protocol intact; do not display untrusted bytes
        // directly in an interactive terminal without application-level filtering.
        let mut stdout = io::stdout().lock();
        stdout.write_all(&response)?;
        stdout.write_all(b"\n")?;
        Ok(())
    })
}
