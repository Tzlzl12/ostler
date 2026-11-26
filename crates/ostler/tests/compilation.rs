mod support;

use std::{
    sync::{Arc, Barrier, mpsc},
    thread,
};

use futures::executor::block_on;
use ostler::{
    ArtifactCompiler, CompiledArtifact, Error, Kernel, Limits, Manifest, ProfileOutcome as Outcome,
    ProfilePhase as Stage, ProfileRecord, Profiler,
};

fn assert_send_sync<T: Send + Sync>() {}

fn records(profiler: &Profiler, phase: Stage) -> Vec<ProfileRecord> {
    profiler
        .snapshot()
        .completed
        .into_iter()
        .filter(|record| record.phase == phase)
        .collect()
}

#[test]
fn background_compilation_does_not_block_kernel_driving_and_registers_cleanly() {
    assert_send_sync::<ArtifactCompiler>();
    assert_send_sync::<CompiledArtifact>();

    let mut kernel = Kernel::new(Limits::default()).expect("kernel");
    let live_host = kernel
        .register_host(
            "live-host",
            support::provider_manifest("live-host"),
            |_cap: &str, _method: &str, payload: &[u8]| Ok([b"host:", payload].concat()),
        )
        .expect("register host provider");

    let compiler = kernel.compiler();
    let wasm = support::component("");
    let compiled_ready = Arc::new(Barrier::new(2));
    let (release_tx, release_rx) = mpsc::channel::<()>();

    let worker_ready = Arc::clone(&compiled_ready);
    let handle = thread::spawn(move || {
        let compiled = compiler
            .compile(support::provider_manifest("bg-plugin"), &wasm)
            .expect("background compile succeeds");
        assert_eq!(compiled.manifest().id, "bg-plugin");
        worker_ready.wait();
        release_rx.recv().expect("release signal");
        compiled
    });

    // Wait until the worker has finished compiling and is holding the CompiledArtifact,
    // then prove the main thread can still drive Kernel work without borrowing conflicts.
    compiled_ready.wait();
    let reply = support::call(&mut kernel, live_host, "record", b"during-bg-compile")
        .expect("drive kernel while worker holds compiler and compiled artifact");
    assert_eq!(reply, b"host:during-bg-compile");

    release_tx.send(()).expect("send release");
    let compiled = handle.join().expect("join compiler worker");

    let artifact_id = kernel
        .install_compiled(compiled)
        .expect("install compiled artifact");
    assert_eq!(
        kernel.artifact_manifest(artifact_id).expect("manifest").id,
        "bg-plugin"
    );
    assert!(
        kernel.packages().is_empty(),
        "raw compiled install must not occupy package provenance"
    );

    let ids = support::activate(&mut kernel, vec![support::spec("bg-instance", artifact_id)])
        .expect("activate compiled artifact");
    let out = support::call(&mut kernel, ids[0], "echo", b"hello-bg").expect("call instance");
    assert_eq!(out, b"hello-bg");

    support::stop(&mut kernel, ids[0]).expect("stop instance");
    kernel
        .unload_artifact(artifact_id)
        .expect("unload compiled artifact");
}

#[test]
fn artifact_compiler_matches_install_validation_and_error_semantics() {
    let kernel = Kernel::new(Limits {
        max_component_bytes: 32,
        ..Limits::default()
    })
    .expect("kernel");
    let compiler = kernel.compiler();

    let mut invalid_manifest = support::provider_manifest("valid");
    invalid_manifest.id = String::new();
    let manifest_err = compiler
        .compile(invalid_manifest, b"ignored")
        .expect_err("invalid manifest must fail");
    assert!(
        matches!(manifest_err, Error::InvalidManifest(_)),
        "expected InvalidManifest, got {manifest_err:?}"
    );

    let size_err = compiler
        .compile(support::provider_manifest("oversized"), &[0u8; 33])
        .expect_err("oversized component must fail");
    assert_eq!(
        size_err,
        Error::PayloadTooLarge {
            limit: 32,
            actual: 33,
        }
    );

    let compile_err = compiler
        .compile(support::provider_manifest("bad-bytes"), b"not-a-component")
        .expect_err("invalid component bytes must fail");
    assert!(
        matches!(compile_err, Error::ComponentCompile(_)),
        "expected ComponentCompile, got {compile_err:?}"
    );

    let empty_component = wasm_encoder::Component::new().finish();
    let abi_err = compiler
        .compile(support::provider_manifest("wrong-abi"), &empty_component)
        .expect_err("component missing plugin exports must fail ABI validation");
    assert!(
        matches!(abi_err, Error::ComponentAbiMismatch(_)),
        "expected ComponentAbiMismatch, got {abi_err:?}"
    );
}

#[test]
fn install_compiled_rejects_foreign_kernel_before_quota_and_respects_max_artifacts() {
    let kernel_a = Kernel::new(Limits::default()).expect("kernel a");
    let mut kernel_b = Kernel::new(Limits {
        max_artifacts: 1,
        ..Limits::default()
    })
    .expect("kernel b");

    let wasm = support::component("");
    let foreign_when_empty = kernel_a
        .compiler()
        .compile(support::provider_manifest("foreign-1"), &wasm)
        .expect("compile for kernel a");
    let foreign_when_full = kernel_a
        .compiler()
        .compile(support::provider_manifest("foreign-2"), &wasm)
        .expect("compile second for kernel a");

    let err_empty = kernel_b
        .install_compiled(foreign_when_empty)
        .expect_err("foreign artifact must be rejected by kernel b");
    assert_eq!(err_empty, Error::UnknownArtifact);

    let first = kernel_b
        .compiler()
        .compile(support::provider_manifest("local-1"), &wasm)
        .expect("compile for kernel b");
    let first_id = kernel_b
        .install_compiled(first)
        .expect("foreign rejection must not consume quota");

    let err_full_foreign = kernel_b
        .install_compiled(foreign_when_full)
        .expect_err("foreign artifact must still return UnknownArtifact when target kernel is full");
    assert_eq!(err_full_foreign, Error::UnknownArtifact);

    let second = kernel_b
        .compiler()
        .compile(support::provider_manifest("local-2"), &wasm)
        .expect("compile second for kernel b");
    let quota_err = kernel_b
        .install_compiled(second)
        .expect_err("max_artifacts = 1 must block second compiled install");
    assert!(
        matches!(quota_err, Error::ResourceLimit(_)),
        "expected ResourceLimit, got {quota_err:?}"
    );

    kernel_b
        .unload_artifact(first_id)
        .expect("unload first artifact");
    let replacement = kernel_b
        .compiler()
        .compile(support::provider_manifest("local-3"), &wasm)
        .expect("compile replacement for kernel b");
    let replacement_id = kernel_b
        .install_compiled(replacement)
        .expect("install succeeds after unloading");
    assert_ne!(replacement_id, first_id);
}

#[test]
fn install_preserves_fast_fail_order_and_profiler_records_both_paths() {
    let profiler = Profiler::default();
    let limits = Limits {
        max_artifacts: 1,
        ..Limits::default()
    };
    let max_bytes = limits.max_component_bytes;
    let (mut kernel, empty) = Kernel::builder()
        .profiler(profiler.clone())
        .limits(limits)
        .prepare()
        .expect("prepare profiled kernel");
    assert!(block_on(empty.wait()).expect("empty startup").instances().is_empty());

    let wasm = support::component("");
    let compiled = kernel
        .compiler()
        .compile(support::provider_manifest("split-plugin"), &wasm)
        .expect("standalone compile");

    let validate_records = records(&profiler, Stage::ManifestValidate);
    let compile_records = records(&profiler, Stage::Compile);
    let abi_records = records(&profiler, Stage::AbiValidate);
    assert_eq!(validate_records.len(), 1);
    assert_eq!(compile_records.len(), 1);
    assert_eq!(abi_records.len(), 1);
    assert!(records(&profiler, Stage::Install).is_empty());

    let kernel_id = compile_records[0].kernel;
    assert!(kernel_id.is_some());
    for record in [&validate_records[0], &compile_records[0], &abi_records[0]] {
        assert_eq!(record.outcome, Some(Outcome::Success));
        assert_eq!(record.kernel, kernel_id);
        assert_eq!(record.parent, None);
    }

    let first_id = kernel
        .install_compiled(compiled)
        .expect("install compiled artifact");
    let installs = records(&profiler, Stage::Install);
    assert_eq!(installs.len(), 1);
    assert_eq!(installs[0].outcome, Some(Outcome::Success));
    assert_eq!(installs[0].kernel, kernel_id);
    assert_eq!(installs[0].artifact, Some(first_id));

    // Kernel is now at max_artifacts = 1. Synchronous install must still check:
    // ManifestValidate -> PayloadTooLarge -> ResourceLimit("artifacts") -> Compile.
    let mut bad_manifest = Manifest::parse(
        r#"
id = "ok"
version = "1.0.0"
"#,
    )
    .expect("parse manifest");
    bad_manifest.id.clear();
    let bad_manifest_err = kernel
        .install(bad_manifest, b"not-wasm")
        .expect_err("invalid manifest must fail before quota");
    assert!(matches!(bad_manifest_err, Error::InvalidManifest(_)));

    let oversized = vec![0u8; max_bytes + 1];
    let oversized_err = kernel
        .install(support::provider_manifest("too-big"), &oversized)
        .expect_err("oversized component must fail before quota");
    assert_eq!(
        oversized_err,
        Error::PayloadTooLarge {
            limit: max_bytes,
            actual: max_bytes + 1,
        }
    );

    let quota_err = kernel
        .install(support::provider_manifest("quota-hit"), b"not-a-component")
        .expect_err("quota must fail before compiling invalid bytes");
    assert!(
        matches!(quota_err, Error::ResourceLimit(_)),
        "expected ResourceLimit, got {quota_err:?}"
    );
    assert_eq!(
        records(&profiler, Stage::Compile).len(),
        1,
        "quota fast-fail must not create a Compile record"
    );

    kernel
        .unload_artifact(first_id)
        .expect("unload first artifact");
    let sync_id = kernel
        .install(support::provider_manifest("sync-plugin"), &wasm)
        .expect("synchronous install succeeds");
    let sync_install = records(&profiler, Stage::Install)
        .into_iter()
        .find(|record| record.artifact == Some(sync_id))
        .expect("sync install record");
    let sync_compile = records(&profiler, Stage::Compile)
        .pop()
        .expect("sync compile record");
    assert_eq!(sync_compile.parent, Some(sync_install.id));
    assert_eq!(sync_compile.kernel, kernel_id);
}
