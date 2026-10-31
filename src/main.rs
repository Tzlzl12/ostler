use std::{
    fs::File,
    io::{Read, Write},
    process::ExitCode,
};

use futures::executor::block_on;
use kernel::{InstanceSpec, Kernel, Limits, Manifest};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("kernel: {}", error.to_string().escape_debug());
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && args[0] == "--help" {
        println!("kernel <manifest.toml> <plugin.component.wasm> <capability> <method> [payload]");
        return Ok(());
    }
    if !(4..=5).contains(&args.len()) {
        return Err("expected manifest, component, capability, method, and optional UTF-8 payload; see --help".into());
    }
    let limits = Limits::default();
    let manifest = read_bounded(&args[0], 64 * 1024)?;
    let manifest = Manifest::parse(std::str::from_utf8(&manifest)?)?;
    let bytes = read_bounded(&args[1], limits.max_component_bytes)?;
    let capability = args[2].to_str().ok_or("capability must be UTF-8")?;
    let method = args[3].to_str().ok_or("method must be UTF-8")?;
    let payload = match args.get(4) {
        Some(arg) => arg
            .to_str()
            .ok_or("payload must be UTF-8")?
            .as_bytes()
            .to_vec(),
        None => Vec::new(),
    };

    let mut kernel = Kernel::new(limits)?;
    let artifact = kernel.install(manifest, &bytes)?;
    let activation = kernel.activate(vec![InstanceSpec::new("main", artifact)])?;
    block_on(kernel.drive());
    let id = block_on(activation.wait())?[0];
    let response = match kernel
        .capability(id, capability)
        .and_then(|handle| kernel.submit(&handle, method, payload))
    {
        Ok(call) => {
            block_on(kernel.drive());
            block_on(call.wait())
        }
        Err(error) => Err(error),
    };
    // Even local admission errors must close an already activated guest.
    let stopped = match kernel.stop(id) {
        Ok(stop) => {
            block_on(kernel.drive());
            block_on(stop.wait())
        }
        Err(error) => Err(error),
    };
    let response = response?;
    stopped?;
    std::io::stdout().write_all(&response)?;
    Ok(())
}

fn read_bounded(
    path: &std::ffi::OsStr, limit: usize,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err("input file exceeds its size limit".into());
    }
    Ok(bytes)
}
