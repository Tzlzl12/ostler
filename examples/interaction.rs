//! A data-driven host: no compiled-in plugin identities, package paths, or bindings.

use std::{
    io::{self, Write},
    path::PathBuf,
};

use futures::executor::block_on;
use kernel::{BehaviorPolicy, Kernel};

const USAGE: &str =
    "usage: interaction <runtime.toml> <instance> <capability> <method> [UTF-8 payload]";

fn main() {
    if let Err(error) = run() {
        eprintln!("{}", error.to_string().escape_debug());
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let config_path = PathBuf::from(args.next().ok_or(USAGE)?);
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

    // Program-side configuration grants behavior, not a duplicate parameter table.
    let policy = BehaviorPolicy::default()
        .allow_config_read()
        .allow_package_loading()
        .allow_dependency_start();
    let (mut kernel, startup) = Kernel::builder()
        .policy(policy)
        .config_file(config_path)
        .prepare()?;

    block_on(async {
        kernel.drive().await;
        let enabled = startup.wait().await?;
        // Save call errors until after all of this batch's cleanups were attempted.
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
