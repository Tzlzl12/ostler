//! A data-driven host: no compiled-in plugin identities, package paths, or bindings.

use std::{
    io::{self, Write},
    path::PathBuf,
};

use futures::executor::block_on;
use kernel::{Kernel, Limits, PluginManager, RuntimeConfig};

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

    let config = RuntimeConfig::read(config_path)?;
    let mut manager = PluginManager::new(Kernel::new(Limits::default())?);
    let loaded = manager.load_packages(&config)?;
    if !loaded.is_success() {
        for failure in loaded.failures {
            eprintln!(
                "{}",
                format!("{}: {}", failure.directory.display(), failure.error).escape_debug()
            );
        }
        return Err(
            "some directory packages could not be registered; no plugins were enabled".into(),
        );
    }

    block_on(async {
        let enabled = manager.enable(&config).await?;
        // Save call errors until after all of this batch's cleanups were attempted.
        let response: Result<Vec<u8>, Box<dyn std::error::Error>> = async {
            let id = enabled
                .instance(&instance)
                .ok_or("call instance was not started by this request")?;
            let kernel = manager.kernel_mut();
            let handle = kernel.capability(id, &capability)?;
            let operation = kernel.submit(&handle, &method, payload.into_bytes())?;
            kernel.drive().await;
            Ok(operation.wait().await?)
        }
        .await;
        let stopped = manager.stop(&enabled).await;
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
