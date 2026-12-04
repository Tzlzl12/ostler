mod run;
mod tools;

use std::{
    error::Error,
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

use futures::executor::block_on;
use ostler::{BehaviorPolicy, Kernel, Manifest, PluginPackager};

use crate::{
    args::{CallArgs, Command},
    host::{self, InvocationOutcome},
};

type CommandResult<T> = Result<T, Box<dyn Error>>;

pub(crate) fn run(command: Command) -> CommandResult<()> {
    match command {
        Command::Package { input, out_dir } => {
            let packaged = PluginPackager::default().package(input, out_dir)?;
            let mut stdout = io::stdout().lock();
            writeln!(
                stdout,
                "{}",
                packaged
                    .directory()
                    .as_os_str()
                    .to_string_lossy()
                    .escape_debug()
            )?;
            Ok(())
        }
        Command::GenerateClient {
            directory,
            capability,
            client_name,
            output,
        } => {
            let manifest = ostler::read_package_manifest(directory)?;
            let source = ostler::generate_guest_client(&manifest, &capability, &client_name)?;
            let parent = output
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            let mut builder = tempfile::Builder::new();
            builder.prefix(".kernel-client-");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                builder.permissions(std::fs::Permissions::from_mode(0o666));
            }
            let mut staging = builder.tempfile_in(parent)?;
            staging.write_all(source.as_bytes())?;
            staging
                .persist_noclobber(&output)
                .map_err(|error| error.error)?;
            writeln!(
                io::stdout().lock(),
                "{}",
                output.as_os_str().to_string_lossy().escape_debug()
            )?;
            Ok(())
        }
        Command::Inspect { directory, json } => {
            let manifest = ostler::read_package_manifest(directory)?;
            let mut stdout = io::stdout().lock();
            if json {
                serde_json::to_writer_pretty(&mut stdout, &manifest)?;
                writeln!(stdout)?;
            } else {
                inspect_text(&mut stdout, &manifest)?;
            }
            Ok(())
        }
        Command::Call(args) => call(args),
        Command::Tools { tool_config, json } => tools::list(&tool_config, json),
        Command::Run(args) => run::execute(args),
    }
}

fn inspect_text(output: &mut impl Write, manifest: &Manifest) -> io::Result<()> {
    writeln!(output, "Plugin: {} {}", manifest.id, manifest.version)?;
    writeln!(
        output,
        "Declarations only; this does not prove the package can run."
    )?;
    writeln!(output, "Capabilities:")?;
    for (name, capability) in &manifest.provides {
        writeln!(output, "  {name} {}", capability.version)?;
        for (method, command) in &capability.commands {
            write!(output, "    {method}: dependencies [")?;
            for (index, dependency) in command.dependencies.iter().enumerate() {
                if index != 0 {
                    write!(output, ", ")?;
                }
                write!(output, "{dependency}")?;
            }
            writeln!(output, "]")?;
        }
    }
    writeln!(output, "Dependencies:")?;
    for (alias, dependency) in &manifest.dependencies {
        writeln!(
            output,
            "  {alias}: {} {} (optional: {})",
            dependency.id, dependency.version, dependency.optional
        )?;
    }
    Ok(())
}
fn call(args: CallArgs) -> CommandResult<()> {
    let policy = BehaviorPolicy::default()
        .allow_config_read()
        .allow_package_loading()
        .allow_dependency_start();
    let (mut kernel, startup) = Kernel::builder()
        .policy(policy)
        .config_file(&args.config)
        .prepare()?;
    // Preparation resolves the actual configuration limits but executes no guest
    // code. Reject invalid input before driving the queued startup operation.
    let payload = read_payload(
        args.data,
        args.input_file.as_deref(),
        args.stdin,
        kernel.limits().max_payload_bytes,
    )?;
    let outcome = block_on(host::invoke(
        &mut kernel,
        startup,
        &args.instance,
        &args.capability,
        None,
        &args.method,
        payload,
    ))?;
    write_response(outcome)
}

fn write_response(outcome: InvocationOutcome) -> CommandResult<()> {
    let mut cleanup_failed = false;
    for entry in outcome.stopped.results {
        if let Err(error) = entry.result {
            eprintln!(
                "{}",
                format!("cleanup failed for {}: {error}", entry.name).escape_debug()
            );
            cleanup_failed = true;
        }
    }
    let response = outcome.response?;
    if cleanup_failed {
        return Err("one or more plugins failed to stop".into());
    }
    // The response is a byte protocol: do not append a newline or render it.
    let mut stdout = io::stdout().lock();
    stdout.write_all(&response)?;
    stdout.flush()?;
    Ok(())
}

fn read_payload(
    data: Option<String>, input_file: Option<&Path>, stdin: bool, limit: usize,
) -> CommandResult<Vec<u8>> {
    if let Some(data) = data {
        check_payload_size(data.len(), limit)?;
        return Ok(data.into_bytes());
    }
    if let Some(path) = input_file {
        let file = File::open(path)?;
        return read_bounded(file, limit);
    }
    if stdin {
        return read_bounded(io::stdin().lock(), limit);
    }
    Ok(Vec::new())
}

fn read_bounded(reader: impl Read, limit: usize) -> CommandResult<Vec<u8>> {
    // The extra byte detects overflow without reading an unbounded stream.
    let read_limit = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
    let mut bytes = Vec::new();
    reader.take(read_limit).read_to_end(&mut bytes)?;
    check_payload_size(bytes.len(), limit)?;
    Ok(bytes)
}

fn check_payload_size(size: usize, limit: usize) -> CommandResult<()> {
    if size > limit {
        return Err(format!("input payload exceeds max_payload_bytes ({size} > {limit})").into());
    }
    Ok(())
}
