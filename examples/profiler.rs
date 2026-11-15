//! Host-owned tracing presentation and independent lifecycle snapshots.

#[path = "support/logging.rs"]
mod logging;

use std::path::PathBuf;

use futures::executor::block_on;
use ostler::{Kernel, Profiler};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let config = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/runtime.toml"));
    if args.next().is_some() {
        return Err("usage: profiler [runtime.toml]".into());
    }
    logging::init()?;
    let profiler = Profiler::default();
    let result = run(config, profiler.clone());
    // This also works after preparation failed or the Kernel was dropped. A GUI
    // would consume the same owned snapshot rather than parsing these lines.
    let snapshot = profiler.snapshot();
    eprintln!("session operation record parent cause phase name wall_ms result");
    for record in snapshot.completed.iter().chain(&snapshot.active) {
        eprintln!(
            "{} {} {} {:?} {:?} {:?} {:?} {:.3} {:?}",
            record.session,
            record.operation,
            record.id,
            record.parent,
            record.submitted_by,
            record.phase,
            record.name,
            record.elapsed(snapshot.captured_at).as_secs_f64() * 1000.0,
            record.outcome,
        );
    }
    eprintln!(
        "active={} dropped={} evicted={}",
        snapshot.active.len(),
        snapshot.dropped,
        snapshot.evicted
    );
    // Do not print filesystem/guest errors without escaping terminal controls.
    result.map_err(|error| error.to_string().escape_debug().to_string().into())
}

fn run(config: PathBuf, profiler: Profiler) -> Result<(), Box<dyn std::error::Error>> {
    let (mut kernel, startup) = Kernel::builder()
        .profiler(profiler)
        .policy(ostler::behavior_policy!("examples/host-policy.toml"))
        .config_file(config)
        .prepare()?;
    block_on(async {
        kernel.drive().await;
        let enabled = startup.wait().await?;
        let stopped = kernel.stop_batch(&enabled).await;
        if !stopped.is_success() {
            return Err(format!("cleanup failed: {:?}", stopped.results).into());
        }
        Ok(())
    })
}
