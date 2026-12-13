use super::*;
use ostler::{CompileError, Component};
use ostler_build::{BuildOptions, componentize};
use std::sync::LazyLock;

static PROVIDER: LazyLock<Vec<u8>> = LazyLock::new(|| {
    build::build_guests();
    build::guest("provider")
});

fn compile(engine: &Engine, core: &[u8]) -> Component {
    engine
        .compile(&componentize(core, &BuildOptions::default()).unwrap())
        .unwrap()
}
fn forwarder(engine: &Engine) -> Component {
    static CORE: LazyLock<Vec<u8>> = LazyLock::new(|| {
        assert!(
            build::cargo("build")
                .current_dir(build::fixture().join("../astra_runtime"))
                .status()
                .unwrap()
                .success()
        );
        build::guest("rollback")
    });
    compile(engine, &CORE)
}

// EO-T40/43. A trap in the child produces a returned application error in
// the real SDK parent. A replacement never acquires the old binding.
#[test]
fn only_the_trapping_child_faults_and_the_binding_remains_fixed() {
    let engine = Engine::new().unwrap();
    let component = compile(&engine, &PROVIDER);
    let forward = forwarder(&engine);
    let (rt, mut pump, rx) = observed(&engine, detailed(), |_| {});
    let leaf = pump.run(rt.start(&component)).unwrap();
    pump.run(leaf.call(&store(), "write", b"[1]".to_vec()))
        .unwrap();
    let parent = pump
        .run(
            rt.instantiate(&forward)
                .bind("target", &leaf)
                .unwrap()
                .start(),
        )
        .unwrap();
    let error = pump
        .run(parent.call(&store(), "read-key", br#"["trap"]"#.to_vec()))
        .unwrap_err();
    assert!(
        matches!(&error, CallError::Returned(ReturnedError::GuestReported(GuestError::Application(bytes))) if bytes == br#""target failed""#)
    );
    assert!(!format!("{error:?}").contains("116, 97, 114, 103, 101, 116"));
    let replacement = pump.run(rt.start(&component)).unwrap();
    let snap = pump.run(rt.snapshot()).unwrap();
    assert_eq!(snap.instances.len(), 2);
    assert_eq!(snap.instances[0].info.id(), parent.id());
    assert_eq!(snap.instances[1].info.id(), replacement.id());
    assert_eq!(
        &*snap.instances[0].bindings,
        &[("target".into(), leaf.id())]
    );
    assert_eq!(snap.instances[0].execution, ExecutionSummary::Idle);
    assert_eq!(
        pump.run(parent.call(&store(), "read-key", br#"["local"]"#.to_vec()))
            .unwrap(),
        b"100"
    );
    assert!(pump.finish(&rt).is_clean());
    let events = drain(rx, rt.id(), ObservationEnd::Normal);
    let faults: Vec<_> = events
        .iter()
        .filter_map(|e| match e.kind {
            EventKind::FaultDetected { id, kind, .. } => Some((id, kind)),
            _ => None,
        })
        .collect();
    assert_eq!(faults, [(leaf.id(), FaultKind::WasmTrap)]);
    assert!(
        events
            .iter()
            .any(|e| matches!(e.kind, EventKind::ExecutionFinished {
        id, outcome: ExecutionOutcome::ReturnedError, ..} if id == parent.id()))
    );
}

// EO-T44/49/51/52/53. Hold Init on a Native request so the already Ready
// member and both overlapping execution intervals can be queried directly.
#[test]
fn snapshot_during_init_is_a_projection_and_child_time_overlaps() {
    let engine = Engine::new().unwrap();
    let provider = compile(&engine, &PROVIDER);
    let forward = forwarder(&engine);
    let (rt, mut pump, rx) = observed(
        &engine,
        ObservationOptions {
            max_event_bytes: MIN_EVENT_BYTES + 5,
            ..detailed()
        },
        |_| {},
    );
    let start = pump.time.now();
    let (release, gate) = futures::channel::oneshot::channel();
    let leaf = pump
        .run(
            rt.provide(
                spec(Leaf {
                    gate: Some(gate),
                    dropped: Arc::default(),
                })
                .label(Label::new("中文").unwrap()),
            ),
        )
        .unwrap();
    let batch = ActivationBatch::new()
        .add(
            BatchKey::new("first").unwrap(),
            InstanceSpec::new(&provider),
        )
        .unwrap()
        .add(
            BatchKey::new("second").unwrap(),
            InstanceSpec::new(&forward)
                .bind("target", BindingTarget::Existing(leaf.id()))
                .unwrap(),
        )
        .unwrap();
    let mut activate = Box::pin(rt.start_batch(batch));
    assert!(activate.as_mut().now_or_never().is_none());
    pump.idle();
    pump.time.advance(2);
    let snap = pump.run(rt.snapshot()).unwrap();
    assert_eq!(snap.captured_at, start + Duration::from_secs(2));
    assert_eq!(snap.event_watermark, Some(rx.stats().attempted));
    assert_eq!(snap.id, rt.id());
    assert_eq!(snap.usage.instances, 3);
    assert_eq!(snap.usage.active_work, 2);
    assert_eq!(snap.usage.internal_requests, 1);
    assert_eq!(snap.usage.external_requests, 2);
    assert_eq!(snap.usage.external_calls, 0);
    assert_eq!(snap.usage.external_call_bytes, 0);
    assert!(snap.usage.external_request_bytes > 0);
    let [native, ready, starting] = &*snap.instances else {
        panic!()
    };
    assert_eq!(ready.status, InstanceStatus::Ready);
    assert_eq!(ready.execution, ExecutionSummary::Idle);
    assert!(matches!(
        pump.run(rt.instance(ready.info.id())),
        Err(QueryError::NotStarted(Rejection::NotRunning))
    ));
    let ExecutionSummary::Active {
        id: root,
        kind: ExecutionKind::Init,
    } = starting.execution
    else {
        panic!()
    };
    let ExecutionSummary::Active {
        id: child,
        kind: ExecutionKind::Call,
    } = native.execution
    else {
        panic!()
    };
    assert_ne!(root, child);
    release.send(()).unwrap();
    pump.idle();
    activate.now_or_never().unwrap().unwrap();
    assert!(pump.run(rt.instance(ready.info.id())).is_ok());
    assert!(pump.finish(&rt).is_clean());
    let events = drain(rx, rt.id(), ObservationEnd::Normal);
    let published = events
        .iter()
        .find(|e| e.kind == EventKind::InstancePublished { id: leaf.id() })
        .unwrap();
    assert_eq!(published.text.as_deref(), Some("中"));
    assert!(published.truncated);
    assert!(events.windows(2).all(|pair| pair[0].at <= pair[1].at));
    assert!(
        events
            .iter()
            .all(|e| e.at == start || e.at == snap.captured_at)
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e.kind, EventKind::Dispatched {
        execution, parent: Some(parent), ..} if execution == child && parent == root)
                && e.at == start)
    );
    for serial in [root, child] {
        let finished = events.iter().find(|e| matches!(e.kind, EventKind::ExecutionFinished {
            execution, elapsed, outcome: ExecutionOutcome::Success, ..} if execution == serial && elapsed == Duration::from_secs(2))).unwrap();
        assert!(finished.seq > snap.event_watermark.unwrap());
        assert_eq!(finished.at, snap.captured_at);
    }
}

// EO-T54. One running Guest and a second management request occupy both
// external permits while Init-independent dependency work must still run.
#[test]
fn full_event_and_external_queues_do_not_block_nested_calls_or_shutdown() {
    let engine = Engine::new().unwrap();
    let provider = compile(&engine, &PROVIDER);
    let forward = forwarder(&engine);
    let (rt, mut pump, rx) = observed(
        &engine,
        ObservationOptions {
            capacity: 1,
            ..detailed()
        },
        |l| {
            l.admission.max_external_calls = 1;
            l.admission.max_external_requests = 2;
        },
    );
    let leaf = pump.run(rt.start(&provider)).unwrap();
    pump.run(leaf.call(&store(), "write", b"[1]".to_vec()))
        .unwrap();
    let parent = pump
        .run(
            rt.instantiate(&forward)
                .bind("target", &leaf)
                .unwrap()
                .start(),
        )
        .unwrap();
    let cap = store();
    let mut call = Box::pin(parent.call(&cap, "write", b"[77]".to_vec()));
    let mut snap = Box::pin(rt.snapshot());
    assert!(call.as_mut().now_or_never().is_none());
    assert!(snap.as_mut().now_or_never().is_none());
    pump.idle();
    let usage = snap.now_or_never().unwrap().unwrap().usage;
    assert_eq!((usage.external_requests, usage.external_calls), (2, 1));
    assert!(usage.external_call_bytes >= 4);
    assert_eq!(call.now_or_never().unwrap().unwrap(), b"77");
    assert_eq!(pump.finish(&rt).terminated.len(), 2);
    assert!(rx.stats().dropped_full > 0);
    assert_eq!(drain(rx, rt.id(), ObservationEnd::Normal).len(), 1);
}

// Replace only the SDK core call export's body, preserving section lengths,
// allocator, Init, WIT metadata and the original contract. The return area
// holds a result tag at offset 0 and a call-error discriminant at offset 4.
fn with_result_tag(tag: i32) -> Vec<u8> {
    use wasm_encoder::{Function, Instruction::*, MemArg};
    use wasmparser::{Parser, Payload, TypeRef};
    let mut core = PROVIDER.clone();
    let mut index = 0;
    let mut target = None;
    let mut range = None;
    for section in Parser::new(0).parse_all(&core) {
        match section.unwrap() {
            Payload::ImportSection(imports) => {
                for import in imports.into_imports() {
                    if matches!(import.unwrap().ty, TypeRef::Func(_)) {
                        index += 1;
                    }
                }
            }
            Payload::ExportSection(exports) => {
                for export in exports {
                    let export = export.unwrap();
                    if export.name == "kernel:plugin/guest@0.2.0#call" {
                        target = Some(export.index);
                    }
                }
            }
            Payload::CodeSectionEntry(body) => {
                if Some(index) == target {
                    range = Some(body.range());
                    break;
                }
                index += 1;
            }
            _ => {}
        }
    }
    let range = range.unwrap();
    let output =
        &mut core[usize::try_from(range.start).unwrap()..usize::try_from(range.end).unwrap()];
    let mut f = Function::new([]);
    for (offset, value) in [(0, tag), (4, 7)] {
        f.instruction(&I32Const(0))
            .instruction(&I32Const(value))
            .instruction(&I32Store8(MemArg {
                offset,
                align: 0,
                target: Default::default(),
                ordering: None,
            }));
    }
    f.instruction(&I32Const(0));
    let prefix = f.into_raw_body();
    output.fill(0x01); // nop
    output[..prefix.len()].copy_from_slice(&prefix);
    *output.last_mut().unwrap() = 0x0b; // end
    core
}

// EO-T04/40. The exact provider-fault wire variant can be returned repeatedly
// by a healthy Guest, without producing a single trusted fault event.
#[test]
fn guest_reported_provider_fault_is_not_a_technical_fault() {
    let engine = Engine::new().unwrap();
    let (rt, mut pump, rx) = observed(&engine, detailed(), |_| {});
    let guest = pump
        .run(rt.start(&compile(&engine, &with_result_tag(1))))
        .unwrap();
    for _ in 0..2 {
        assert!(matches!(
            pump.run(guest.call(&store(), "write", b"[1]".to_vec())),
            Err(CallError::Returned(ReturnedError::GuestReported(
                GuestError::ProviderFault
            )))
        ));
    }
    assert!(pump.finish(&rt).is_clean());
    let events = drain(rx, rt.id(), ObservationEnd::Normal);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e.kind, EventKind::FaultDetected { .. }))
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(
                e.kind,
                EventKind::ExecutionFinished {
                    outcome: ExecutionOutcome::ReturnedError,
                    ..
                }
            ))
            .count(),
        2
    );
}

// EO-T10/45/50/51/56/57. A truly invalid discriminant and a real Native panic
// use the same public reporting path but retain distinct entry evidence.
#[test]
fn abi_and_native_faults_release_real_resources_before_observers_drop() {
    let engine = Engine::with_config(EngineConfig {
        compilation: CompilationLimits {
            max_compiled_components: 1,
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    let (rt, mut pump, rx) = observed(&engine, detailed(), |l| l.max_diagnostic_message_bytes = 8);
    let component = compile(&engine, &with_result_tag(9));
    let guest = pump.run(rt.start(&component)).unwrap();
    let provider = Leaf::default();
    let dropped = provider.dropped.clone();
    let native = pump.run(rt.provide(spec(provider))).unwrap();
    let snap = pump.run(rt.snapshot()).unwrap();
    drop(component);
    let bytes = componentize(&PROVIDER, &BuildOptions::default()).unwrap();
    assert!(matches!(
        engine.compile(&bytes),
        Err(CompileError::ObjectLimit)
    ));
    let guest_error = pump
        .run(guest.call(&store(), "write", b"[1]".to_vec()))
        .unwrap_err();
    let native_error = pump
        .run(native.call(&store(), "write", b"panic".to_vec()))
        .unwrap_err();
    assert!(dropped.load(Ordering::SeqCst));
    let next = engine.compile(&bytes).unwrap();
    let healthy = pump.run(rt.start(&next)).unwrap();
    drop(next);
    let retained = pump.run(rt.snapshot()).unwrap();
    let runtime = rt.id();
    drop(rt);
    let shutdown = pump.settle().unwrap().unwrap();
    assert_eq!(shutdown.terminated.len(), 1);
    assert_eq!(shutdown.terminated[0].id, healthy.id());
    assert!(shutdown.is_clean());
    let events = drain(rx, runtime, ObservationEnd::Normal);
    assert_eq!(events.last().unwrap().kind, EventKind::RuntimeClosed);
    engine.compile(&bytes).unwrap();
    assert_eq!(snap.instances.len(), 2);
    assert_eq!(retained.instances[0].info.id(), healthy.id());
    for (instance, error, kind, entry) in [
        (
            &guest,
            guest_error,
            // Wasmtime 50.0.1 typed.rs:2758,2781 only reports text here.
            // The injected cause is known to the fixture, not to the host.
            FaultKind::EngineFailure,
            EntryStatus::Unknown,
        ),
        (
            &native,
            native_error,
            FaultKind::NativePanic,
            EntryStatus::Entered,
        ),
    ] {
        assert!(std::error::Error::source(&error).is_none());
        assert!(!format!("{error:?} {error}").contains('语'));
        let CallError::ExecutionFault(f) = error else {
            panic!()
        };
        assert_eq!(f.id, instance.id());
        assert_eq!(f.kind, ExecutionKind::Call);
        assert_eq!(f.entry, entry);
        assert_eq!(f.fault.kind, kind);
        assert!(f.fault.truncated);
        assert!(f.fault.message.len() <= 8);
        if kind == FaultKind::NativePanic {
            assert_eq!(&*f.fault.message, "语语");
        }
        let detected = events
            .iter()
            .position(|e| {
                e.kind
                    == EventKind::FaultDetected {
                        id: f.id,
                        execution: Some(f.execution),
                        kind,
                    }
            })
            .unwrap();
        let ended = events
            .iter()
            .position(|e| e.kind == EventKind::InstanceTerminated { id: f.id })
            .unwrap();
        assert!(detected < ended);
        assert!(events.iter().any(|e| matches!(e.kind, EventKind::ExecutionFinished {
            id, execution, outcome: ExecutionOutcome::Fault, ..} if id == f.id && execution == f.execution)));
    }
}

fn late_init(engine: &Engine) -> Component {
    static CORE: LazyLock<Vec<u8>> = LazyLock::new(|| {
        assert!(
            build::cargo("build")
                .current_dir(build::fixture().join("../astra_observation"))
                .status()
                .unwrap()
                .success()
        );
        build::guest("late_init")
    });
    compile(engine, &CORE)
}

// EO-T07. A safe late Init failure must keep both completion facts and
// receive its own Stop attempt under a fresh cleanup deadline.
#[test]
fn late_oversize_init_retains_both_facts_and_rolls_back() {
    let engine = Engine::new().unwrap();
    let component = late_init(&engine);
    let (rt, mut pump, rx) = observed(&engine, detailed(), |l| l.calls.max_payload_bytes = 8);
    let (release, gate) = futures::channel::oneshot::channel();
    let leaf = pump
        .run(rt.provide(spec(Leaf {
            gate: Some(gate),
            dropped: Arc::default(),
        })))
        .unwrap();
    let mut start = Box::pin(
        rt.instantiate(&component)
            .bind("target", &leaf)
            .unwrap()
            .timeout(Duration::from_secs(1))
            .start(),
    );
    assert!(start.as_mut().now_or_never().is_none());
    pump.idle();
    pump.time.advance(2);
    pump.idle();
    assert!(start.as_mut().now_or_never().is_none());
    release.send(()).unwrap();
    let error = pump.run(start).unwrap_err();
    let StartError::RolledBack {
        cause: StartCause::AfterExecution(id, ExecutionKind::Init, failure),
        members,
    } = error
    else {
        panic!("{error:?}")
    };
    assert!(failure.deadline_exceeded());
    assert_eq!(
        failure.output_limit(),
        Some(LimitViolation {
            resource: LimitResource::OutputBytes,
            limit: 8,
            observed: ObservedAmount::Exact(32),
        })
    );
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].id, id);
    assert!(matches!(
        members[0].reason,
        TerminationReason::ActivationRollback
    ));
    assert!(matches!(members[0].cleanup, CleanupOutcome::Completed));
    let shutdown = pump.finish(&rt);
    assert!(shutdown.is_clean());
    assert_eq!(shutdown.terminated.len(), 1);
    assert_eq!(shutdown.terminated[0].id, leaf.id());
    let events = drain(rx, rt.id(), ObservationEnd::Normal);
    let outcomes: Vec<_> = events
        .iter()
        .filter_map(|e| match e.kind {
            EventKind::ExecutionFinished {
                id: member,
                kind,
                outcome,
                ..
            } if member == id => Some((kind, outcome)),
            _ => None,
        })
        .collect();
    assert_eq!(
        outcomes,
        [
            (ExecutionKind::Instantiate, ExecutionOutcome::Success),
            (ExecutionKind::Init, ExecutionOutcome::AfterExecution),
            (ExecutionKind::Stop, ExecutionOutcome::Success),
        ]
    );
}

// LA-T24. A fault in the actual Existing provider precedes the Guest's
// safe error return. The rollback report must identify both ends of the edge.
#[test]
fn existing_provider_lost_during_init_identifies_both_instances() {
    struct Broken;
    impl HostProvider for Broken {
        fn call<'a>(
            &'a mut self, _: ProviderRequest<'a>,
        ) -> ProviderFuture<'a, ProviderResult<Vec<u8>>> {
            Box::pin(async { panic!("provider failed during Init") })
        }
    }
    let engine = Engine::new().unwrap();
    let component = late_init(&engine);
    let (rt, mut pump, rx) = observed(&engine, detailed(), |_| {});
    let other = pump.run(rt.provide(spec(Leaf::default()))).unwrap();
    let leaf = pump.run(rt.provide(spec(Broken))).unwrap();
    let error = pump
        .run(
            rt.instantiate(&component)
                .bind("target", &leaf)
                .unwrap()
                .start(),
        )
        .unwrap_err();
    let StartError::RolledBack {
        cause: StartCause::ProviderUnavailable { member, provider },
        members,
    } = error
    else {
        panic!("{error:?}")
    };
    assert_eq!(provider, leaf.id());
    assert_ne!(member, leaf.id());
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].id, member);
    assert!(matches!(members[0].cleanup, CleanupOutcome::Completed));
    let shutdown = pump.finish(&rt);
    assert_eq!(shutdown.terminated.len(), 1);
    assert_eq!(shutdown.terminated[0].id, other.id());
    let events = drain(rx, rt.id(), ObservationEnd::Normal);
    assert!(
        events
            .iter()
            .any(|e| matches!(e.kind, EventKind::FaultDetected {
        id, kind: FaultKind::NativePanic, .. } if id == provider))
    );
    assert!(
        !events
            .iter()
            .any(|e| e.kind == EventKind::InstancePublished { id: member })
    );
}
