mod support;

use std::{collections::BTreeSet, fs, hint::black_box, path::PathBuf, time::Instant};

use futures::executor::block_on;
use ostler::{
    AssemblyRequest, BehaviorPolicy, CancelResult, CollectionLimits, Error, InstanceCandidate,
    Kernel, Limits, PluginCollection, ProfileOptions, ProfileOutcome as Outcome,
    ProfilePhase as Stage, ProfileProvider, ProfileRecord, Profiler,
};
use support::*;

fn kernel(profiler: Option<&Profiler>) -> Kernel {
    let mut builder = Kernel::builder().policy(
        BehaviorPolicy::default()
            .allow_dependency_start()
            .allow_package_loading(),
    );
    if let Some(profiler) = profiler {
        builder = builder.profiler(profiler.clone());
    }
    let (kernel, empty) = builder.prepare().unwrap();
    assert!(block_on(empty.wait()).unwrap().instances().is_empty());
    kernel
}

fn records(profiler: &Profiler, phase: Stage) -> Vec<ProfileRecord> {
    profiler
        .snapshot()
        .completed
        .into_iter()
        .filter(|record| record.phase == phase)
        .collect()
}

#[test]
fn preparation_failures_remain_readable_without_a_kernel() {
    let profiler = Profiler::default();
    let result = Kernel::builder()
        .profiler(profiler.clone())
        .policy(BehaviorPolicy::default().allow_config_read())
        .config_file("/this-kernel-profiler-file-does-not-exist/runtime.toml")
        .prepare();
    assert!(result.is_err());
    assert_eq!(
        records(&profiler, Stage::Prepare)[0].outcome,
        Some(Outcome::Failed)
    );
    assert_eq!(
        records(&profiler, Stage::ConfigurationRead)[0].outcome,
        Some(Outcome::Failed)
    );
    assert!(records(&profiler, Stage::Construct).is_empty());
    assert!(profiler.snapshot().active.is_empty());

    assert!(
        Kernel::builder()
            .profiler(profiler.clone())
            .limits(Limits {
                max_instances: 0,
                ..Limits::default()
            })
            .prepare()
            .is_err()
    );
    assert_eq!(
        records(&profiler, Stage::ConfigurationValidate)
            .last()
            .unwrap()
            .outcome,
        Some(Outcome::Failed)
    );
    assert_eq!(records(&profiler, Stage::Prepare).len(), 2);
}

#[test]
fn compile_once_and_initialize_distinct_instances_with_bounded_parent_intervals() {
    let profiler = Profiler::default();
    let mut k = kernel(Some(&profiler));
    let artifact = k
        .install(provider_manifest("plugin"), &component(""))
        .unwrap();
    let compile = records(&profiler, Stage::Compile).pop().unwrap();
    let install = records(&profiler, Stage::Install).pop().unwrap();
    assert_eq!(compile.parent, Some(install.id));
    assert_eq!(install.artifact, Some(artifact));
    let operation = k
        .activate(vec![spec("one", artifact), spec("two", artifact)])
        .unwrap();
    let queued = profiler.snapshot();
    assert!(
        queued
            .active
            .iter()
            .any(|record| record.phase == Stage::QueueWait)
    );
    assert!(records(&profiler, Stage::Instantiate).is_empty());
    // Capturing while undriven must not execute guest code.
    let queue_id = queued
        .active
        .iter()
        .find(|record| record.phase == Stage::QueueWait)
        .unwrap()
        .id;
    let ids = block_on(wait(&mut k, operation)).unwrap();
    assert_ne!(ids[0], ids[1]);
    assert_eq!(records(&profiler, Stage::Compile).len(), 1);
    let initialized = records(&profiler, Stage::Init);
    assert_eq!(initialized.len(), 2);
    assert_eq!(
        initialized
            .iter()
            .map(|record| record.instance.unwrap())
            .collect::<BTreeSet<_>>(),
        ids.iter().copied().collect()
    );
    assert!(
        initialized
            .iter()
            .all(|record| record.artifact == Some(artifact))
    );
    let completed_queue = records(&profiler, Stage::QueueWait).pop().unwrap();
    assert_eq!(completed_queue.id, queue_id);
    assert!(completed_queue.ended.unwrap() >= queued.captured_at);
    assert_eq!(records(&profiler, Stage::Ready).len(), 2);
    assert_eq!(records(&profiler, Stage::InstanceStart).len(), 2);
    assert_eq!(records(&profiler, Stage::Publish).len(), 1);

    let snapshot = profiler.snapshot();
    for child in &snapshot.completed {
        if let Some(parent) = child
            .parent
            .and_then(|id| snapshot.completed.iter().find(|record| record.id == id))
        {
            assert!(child.started >= parent.started, "{child:?} {parent:?}");
            assert!(child.ended <= parent.ended, "{child:?} {parent:?}");
        }
    }
    for id in ids {
        stop(&mut k, id).unwrap();
    }
    assert_eq!(records(&profiler, Stage::Stop).len(), 2);
    assert!(profiler.snapshot().active.is_empty());
}

#[test]
fn low_level_plan_handoff_does_not_invent_correlation() {
    let profiler = Profiler::default();
    let mut k = kernel(Some(&profiler));
    let bytes = component("");
    let provider = k.install(provider_manifest("provider"), &bytes).unwrap();
    let consumer = k
        .install(
            consumer_manifest("consumer", false),
            &component("init-record"),
        )
        .unwrap();
    let request = AssemblyRequest::new(["consumer"])
        .allow_start(spec("provider", provider))
        .allow_start(spec("consumer", consumer));
    let plan = k.assemble(request).unwrap();
    let assembly = records(&profiler, Stage::Assemble).pop().unwrap();
    assert!(records(&profiler, Stage::Init).is_empty());
    let operation = k.prepare_activation(plan).unwrap();
    let enabled = block_on(wait(&mut k, operation)).unwrap();
    let ids = [enabled.instance("provider").unwrap(), enabled.instance("consumer").unwrap()];
    let activation = records(&profiler, Stage::Activate).pop().unwrap();
    assert_ne!(assembly.operation, activation.operation);
    assert_eq!(activation.submitted_by, None);
    assert!(records(&profiler, Stage::Binding).iter().any(|record| {
        record.binding.as_ref().is_some_and(|binding| matches!(&binding.provider, ProfileProvider::Candidate(name) if name == "provider"))
    }));
    assert!(records(&profiler, Stage::Binding).iter().any(|record| {
        record.binding.as_ref().is_some_and(
            |binding| matches!(binding.provider, ProfileProvider::Instance(id) if id == ids[0]),
        )
    }));
    assert_eq!(call(&mut k, ids[0], "log", b"").unwrap(), b"init\n");
    stop(&mut k, ids[1]).unwrap();
    stop(&mut k, ids[0]).unwrap();
}

#[test]
fn library_enable_keeps_submission_cause_without_false_temporal_parent() {
    let profiler = Profiler::default();
    let mut k = kernel(Some(&profiler));
    let artifact = k.install(provider_manifest("p"), &component("")).unwrap();
    let request = AssemblyRequest::new(["p"]).allow_start(spec("p", artifact));
    let enabled = block_on(k.enable(request)).unwrap();
    let assembly = records(&profiler, Stage::Assemble).pop().unwrap();
    let activation = records(&profiler, Stage::Activate).pop().unwrap();
    let submit = records(&profiler, Stage::EnableSubmit).pop().unwrap();
    assert_eq!(assembly.operation, activation.operation);
    assert_eq!(activation.submitted_by, Some(submit.id));
    assert_eq!(activation.parent, None);
    assert!(activation.ended > submit.ended);
    assert!(block_on(k.stop_batch(&enabled)).is_success());
}

#[test]
fn observer_drop_is_not_cancellation_but_queued_cancel_is() {
    let profiler = Profiler::default();
    let mut k = kernel(Some(&profiler));
    let artifact = k.install(provider_manifest("p"), &component("")).unwrap();
    let operation = k.activate(vec![spec("cancelled", artifact)]).unwrap();
    assert_eq!(operation.cancel(), CancelResult::QueuedCancelled);
    assert_eq!(
        block_on(wait(&mut k, operation)).unwrap_err(),
        Error::Cancelled
    );
    assert_eq!(
        records(&profiler, Stage::QueueWait)[0].outcome,
        Some(Outcome::Cancelled)
    );
    assert_eq!(
        records(&profiler, Stage::Activate).last().unwrap().outcome,
        Some(Outcome::Cancelled)
    );
    assert!(records(&profiler, Stage::Init).is_empty());
    drop(k.activate(vec![spec("running", artifact)]).unwrap());
    block_on(k.drive());
    let id = k.instances()[0].id;
    assert_eq!(
        records(&profiler, Stage::Activate).last().unwrap().outcome,
        Some(Outcome::Success)
    );
    stop(&mut k, id).unwrap();
}

#[test]
fn driver_drop_closes_queued_and_in_progress_records_as_interrupted() {
    let profiler = Profiler::default();
    let mut k = kernel(Some(&profiler));
    let artifact = k.install(provider_manifest("p"), &component("")).unwrap();
    let operation = k.activate(vec![spec("p", artifact)]).unwrap();
    drop(k);
    assert_eq!(
        block_on(operation.wait()).unwrap_err(),
        Error::DriverDropped
    );
    assert!(profiler.snapshot().active.is_empty());
    assert_eq!(
        records(&profiler, Stage::QueueWait)[0].outcome,
        Some(Outcome::Interrupted)
    );
    assert_eq!(
        records(&profiler, Stage::Activate).last().unwrap().outcome,
        Some(Outcome::Interrupted)
    );

    let (mut k, _) = Kernel::builder()
        .profiler(profiler.clone())
        .limits(Limits {
            fuel_yield_interval: 1,
            ..Limits::default()
        })
        .prepare()
        .unwrap();
    let artifact = k.install(provider_manifest("p"), &component("")).unwrap();
    let operation = k.activate(vec![spec("p", artifact)]).unwrap();
    assert!(poll_until(
        &mut k,
        |_| profiler
            .snapshot()
            .active
            .iter()
            .any(|record| { matches!(record.phase, Stage::Instantiate | Stage::Init) }),
        10_000
    ));
    assert_eq!(operation.cancel(), CancelResult::AlreadyStarted);
    drop(k);
    assert_eq!(
        block_on(operation.wait()).unwrap_err(),
        Error::DriverDropped
    );
    let snapshot = profiler.snapshot();
    assert!(snapshot.active.is_empty());
    assert!(snapshot.completed.iter().any(|record| matches!(
        record.phase,
        Stage::Instantiate | Stage::Init
    ) && record.outcome
        == Some(Outcome::Interrupted)));
}

#[test]
fn init_failure_and_rollback_are_independent_results() {
    let profiler = Profiler::default();
    let mut k = kernel(Some(&profiler));
    let artifact = k
        .install(provider_manifest("p"), &component("init-fail,stop-error"))
        .unwrap();
    assert!(activate(&mut k, vec![spec("p", artifact)]).is_err());
    assert_eq!(
        records(&profiler, Stage::Instantiate)[0].outcome,
        Some(Outcome::Success)
    );
    assert_eq!(
        records(&profiler, Stage::Init)[0].outcome,
        Some(Outcome::Failed)
    );
    assert_eq!(
        records(&profiler, Stage::Rollback)[0].outcome,
        Some(Outcome::Failed)
    );
    assert_eq!(
        records(&profiler, Stage::Cleanup)[0].outcome,
        Some(Outcome::Failed)
    );
    assert_eq!(
        records(&profiler, Stage::Activate).last().unwrap().outcome,
        Some(Outcome::Failed)
    );
    assert!(profiler.snapshot().active.is_empty());
}

#[test]
fn failed_compile_abi_validation_and_labels_are_bounded() {
    let profiler = Profiler::default();
    let mut k = kernel(Some(&profiler));
    assert!(k.install(provider_manifest("p"), b"not wasm").is_err());
    assert_eq!(
        records(&profiler, Stage::Compile)[0].outcome,
        Some(Outcome::Failed)
    );
    assert!(records(&profiler, Stage::AbiValidate).is_empty());
    let empty_component = wat::parse_str("(component)").unwrap();
    assert!(k.install(provider_manifest("p"), &empty_component).is_err());
    assert_eq!(
        records(&profiler, Stage::AbiValidate)[0].outcome,
        Some(Outcome::Failed)
    );
    assert!(
        k.install(provider_manifest(&"界".repeat(200)), b"")
            .is_err()
    );
    let invalid = records(&profiler, Stage::Install).pop().unwrap();
    assert!(invalid.name.unwrap().len() <= 128);
    assert_eq!(invalid.artifact, None);
    assert!(profiler.snapshot().active.is_empty());
}

#[test]
fn storage_exhaustion_and_disabled_collection_preserve_execution() {
    for options in [
        ProfileOptions {
            max_active: 0,
            max_completed: 0,
        },
        ProfileOptions {
            max_active: 1,
            max_completed: 2,
        },
        ProfileOptions {
            max_active: 32,
            max_completed: 2,
        },
    ] {
        let profiler = Profiler::new(options);
        let mut k = kernel(Some(&profiler));
        let artifact = k.install(provider_manifest("p"), &component("")).unwrap();
        let ids = activate(&mut k, vec![spec("p", artifact)]).unwrap();
        assert_eq!(call(&mut k, ids[0], "echo", b"ok").unwrap(), b"ok");
        stop(&mut k, ids[0]).unwrap();
        let snapshot = profiler.snapshot();
        assert!(snapshot.active.is_empty());
        assert!(snapshot.completed.len() <= options.max_completed);
        assert!(snapshot.dropped + snapshot.evicted > 0);
    }
    let unused = Profiler::default();
    let mut k = kernel(None);
    let artifact = k.install(provider_manifest("p"), &component("")).unwrap();
    let id = activate(&mut k, vec![spec("p", artifact)]).unwrap()[0];
    stop(&mut k, id).unwrap();
    assert!(unused.snapshot().completed.is_empty());
}

#[test]
fn shared_collector_distinguishes_kernels_and_instance_incarnations() {
    let profiler = Profiler::default();
    let mut first = kernel(Some(&profiler));
    let mut second = kernel(Some(&profiler));
    let bytes = component("");
    let a = first.install(provider_manifest("p"), &bytes).unwrap();
    let b = second.install(provider_manifest("p"), &bytes).unwrap();
    let first_id = activate(&mut first, vec![spec("same", a)]).unwrap()[0];
    stop(&mut first, first_id).unwrap();
    let next_id = activate(&mut first, vec![spec("same", a)]).unwrap()[0];
    let second_id = activate(&mut second, vec![spec("same", b)]).unwrap()[0];
    assert_ne!(first_id, next_id);
    assert_ne!(first_id, second_id);
    let inits = records(&profiler, Stage::Init);
    assert_eq!(inits[0].session, inits[1].session);
    assert_ne!(inits[0].session, inits[2].session);
    assert_ne!(inits[0].kernel, inits[2].kernel);
    assert_eq!(
        inits
            .iter()
            .map(|r| r.instance.unwrap())
            .collect::<BTreeSet<_>>()
            .len(),
        3
    );
    stop(&mut first, next_id).unwrap();
    stop(&mut second, second_id).unwrap();
}

#[test]
fn directory_reuse_is_explicit_and_does_not_recompile() {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "profiler-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    ));
    let manifest = toml::to_string(&provider_manifest("p")).expect("serialize manifest");
    write_package(&path, &manifest, &component(""));
    let collection = PluginCollection::read(path.join("collection.toml"), &CollectionLimits::default()).unwrap();
    let package = collection.packages().next().unwrap().clone();
    let profiler = Profiler::default();
    let mut k = kernel(Some(&profiler));
    let first = block_on(k.enable(
        AssemblyRequest::new(["first"])
            .allow_start(InstanceCandidate::new("first", package.clone())),
    )).unwrap();
    assert!(block_on(k.stop_batch(&first)).is_success());
    fs::write(path.join("plugin.wasm"), b"changed after verified preparation").unwrap();
    fs::write(path.join("plugin.toml"), b"not reread after indexed preparation").unwrap();
    let second = block_on(k.enable(
        AssemblyRequest::new(["second"])
            .allow_start(InstanceCandidate::new("second", package)),
    )).unwrap();
    assert!(block_on(k.stop_batch(&second)).is_success());
    assert_eq!(records(&profiler, Stage::Compile).len(), 1);
    assert_eq!(records(&profiler, Stage::ComponentRead).len(), 1);
    assert!(records(&profiler, Stage::ManifestRead).is_empty());
    assert_eq!(
        records(&profiler, Stage::PackageLoad)
            .last()
            .unwrap()
            .outcome,
        Some(Outcome::Reused)
    );
    assert!(profiler.snapshot().active.is_empty());
    fs::remove_dir_all(path).unwrap();
}

#[test]
#[ignore = "manual wall-time overhead experiment, not a performance threshold"]
fn measure_assembly_collection_overhead() {
    let profiler = Profiler::default();
    let bytes = component("");
    let mut off = kernel(None);
    let mut on = kernel(Some(&profiler));
    let a = off.install(provider_manifest("p"), &bytes).unwrap();
    let b = on.install(provider_manifest("p"), &bytes).unwrap();
    let mut disabled = Vec::new();
    let mut enabled = Vec::new();
    const SAMPLES: usize = 2000;
    for round in 0..9 {
        for observe in if round % 2 == 0 {
            [false, true]
        } else {
            [true, false]
        } {
            let (k, artifact) = if observe { (&on, b) } else { (&off, a) };
            let start = Instant::now();
            for _ in 0..SAMPLES {
                let request = AssemblyRequest::new(["p"]).allow_start(spec("p", artifact));
                black_box(k.assemble(request).unwrap());
            }
            let per_operation = start.elapsed().as_nanos() / SAMPLES as u128;
            if observe {
                enabled.push(per_operation);
            } else {
                disabled.push(per_operation);
            }
        }
    }
    disabled.sort();
    enabled.sort();
    let start = Instant::now();
    for _ in 0..SAMPLES {
        black_box(profiler.snapshot());
    }
    eprintln!(
        "assembly: 9x{SAMPLES}, median ns/op disabled={} enabled={}; snapshot ns/op={}; evicted={}",
        disabled[4],
        enabled[4],
        start.elapsed().as_nanos() / SAMPLES as u128,
        profiler.snapshot().evicted
    );
}

#[test]
fn graph_errors_and_execution_revalidation_do_not_create_startup_records() {
    let profiler = Profiler::default();
    let mut k = kernel(Some(&profiler));
    let artifact = k
        .install(consumer_manifest("p", false), &component(""))
        .unwrap();
    let request = AssemblyRequest::new(["self"]).allow_start(
        spec("self", artifact).bind("dep", ostler::BindingTarget::Batch("self".into())),
    );
    assert!(k.assemble(request).is_err());
    assert_eq!(
        records(&profiler, Stage::GraphValidate)[0].outcome,
        Some(Outcome::Failed)
    );
    assert_eq!(
        records(&profiler, Stage::Assemble)[0].outcome,
        Some(Outcome::Failed)
    );
    assert!(k.activate(Vec::new()).is_err());
    let operation = k.activate(vec![spec("unbound", artifact)]).unwrap();
    assert!(block_on(wait(&mut k, operation)).is_err());
    assert_eq!(
        records(&profiler, Stage::ActivationValidate)[0].outcome,
        Some(Outcome::Failed)
    );
    assert_eq!(
        records(&profiler, Stage::Activate).last().unwrap().outcome,
        Some(Outcome::Failed)
    );
    assert!(records(&profiler, Stage::InstanceStart).is_empty());
    assert!(profiler.snapshot().active.is_empty());
}
