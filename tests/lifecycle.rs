mod support;

use ostler::{ActivationSite, BindingTarget, Error, FaultKind, InstanceSpec, Kernel, Limits, Phase, Termination};
use support::*;

fn slow() -> Limits {
    Limits {
        fuel: 500_000_000,
        fuel_yield_interval: 10_000,
        ..Limits::default()
    }
}

#[test]
fn rollback_cleans_ready_batch_dependency_once_in_reverse_and_keeps_old_provider() {
    let mut k = Kernel::new(Limits::default()).unwrap();
    let base = component("");
    let shared = k.install(provider_manifest("shared"), &base).unwrap();
    let bridge = k
        .install(
            consumer_manifest("bridge", false),
            &component("forward,cleanup-b"),
        )
        .unwrap();
    let failing = k
        .install(
            consumer_manifest("failing", false),
            &component("init-fail,cleanup-a"),
        )
        .unwrap();
    let sid = activate(&mut k, vec![spec("shared", shared)]).unwrap()[0];
    let result = activate(
        &mut k,
        vec![
            InstanceSpec::new("failing", failing)
                .bind("dep", BindingTarget::Batch("bridge".into())),
            InstanceSpec::new("bridge", bridge).bind("dep", BindingTarget::Existing(sid)),
        ],
    );
    let Err(Error::ActivationFailed { at: ActivationSite::Init(instance), cause, cleanup }) = result else {
        panic!("expected activation failure, got {result:?}");
    };
    assert_eq!(instance.name, "failing");
    assert!(cleanup.is_empty(), "{cleanup:?}");
    assert_eq!(*cause, Error::Application(b"init failed".to_vec()));
    assert_eq!(k.snapshot(sid).unwrap().phase, Phase::Running);
    assert_eq!(call(&mut k, sid, "log", b"").unwrap(), b"A\nB\n");
    assert_eq!(call(&mut k, sid, "count", b"").unwrap(), 2u32.to_le_bytes());
    assert_eq!(call(&mut k, sid, "log", b"").unwrap(), b"A\nB\n");
    for name in ["failing", "bridge"] {
        let snap = k
            .instances()
            .into_iter()
            .find(|item| item.name == name)
            .unwrap();
        assert_eq!(snap.phase, Phase::Ended, "{name}");
        assert_eq!(snap.resource_handles, 0, "{name}");
        assert_eq!(k.capability(snap.id, "echo").unwrap_err(), Error::NotReady);
    }
    assert_eq!(
        call(&mut k, sid, "record", b"after").unwrap(),
        b"provider:3:after"
    );
    assert_eq!(k.snapshot(sid).unwrap().resource_handles, 0);
}

#[test]
fn stop_keeps_the_in_flight_root_able_to_call_its_declared_dependency() {
    let mut k = Kernel::new(slow()).unwrap();
    let bytes = component("");
    let provider = k.install(provider_manifest("b"), &bytes).unwrap();
    let consumer = k.install(consumer_manifest("a", false), &bytes).unwrap();
    let bid = activate(&mut k, vec![spec("b", provider)]).unwrap()[0];
    let aid = activate(
        &mut k,
        vec![InstanceSpec::new("a", consumer).bind("dep", BindingTarget::Existing(bid))],
    )
    .unwrap()[0];
    let root = k
        .submit(
            &k.capability(aid, "echo").unwrap(),
            "burn-then-call",
            1_000_000u64.to_le_bytes().to_vec(),
        )
        .unwrap();
    assert!(poll_until(
        &mut k,
        |kernel| kernel.snapshot(aid).unwrap().in_flight,
        20_000
    ));
    let stopped = k.stop(aid).unwrap();
    assert!(poll_until(
        &mut k,
        |kernel| kernel.snapshot(aid).unwrap().phase == Phase::Stopping,
        20_000
    ));
    assert_eq!(
        k.unload_artifact(consumer),
        Err(Error::ArtifactInUse {
            artifact: consumer,
            instances: vec![aid],
        })
    );
    assert_eq!(
        block_on_wait(&mut k, root).unwrap(),
        b"provider:1:continued"
    );
    assert!(block_on_wait(&mut k, stopped).is_ok());
    let caller = k.snapshot(aid).unwrap();
    assert_eq!(caller.phase, Phase::Ended);
    assert_eq!(caller.termination, Some(Termination::Clean));
    assert_eq!(caller.resource_handles, 0);
    assert_eq!(k.snapshot(bid).unwrap().phase, Phase::Running);
    assert_eq!(call(&mut k, bid, "log", b"").unwrap(), b"continued\n");
    assert_eq!(
        call(&mut k, bid, "record", b"later").unwrap(),
        b"provider:2:later"
    );
}

#[test]
fn reservation_does_not_break_an_older_provider_root_calling_its_dependency() {
    let mut k = Kernel::new(slow()).unwrap();
    let bytes = component("");
    let shared = k.install(provider_manifest("s"), &bytes).unwrap();
    let bridge = k.install(consumer_manifest("b", false), &bytes).unwrap();
    let caller = k.install(consumer_manifest("a", false), &bytes).unwrap();
    let sid = activate(&mut k, vec![spec("s", shared)]).unwrap()[0];
    let bid = activate(
        &mut k,
        vec![InstanceSpec::new("b", bridge).bind("dep", BindingTarget::Existing(sid))],
    )
    .unwrap()[0];
    let aid = activate(
        &mut k,
        vec![InstanceSpec::new("a", caller).bind("dep", BindingTarget::Existing(bid))],
    )
    .unwrap()[0];
    let root = k
        .submit(
            &k.capability(bid, "echo").unwrap(),
            "burn-then-call",
            1_000_000u64.to_le_bytes().to_vec(),
        )
        .unwrap();
    assert!(poll_until(
        &mut k,
        |kernel| kernel.snapshot(bid).unwrap().in_flight,
        20_000
    ));
    let stopped = k.stop(aid).unwrap();
    assert_eq!(
        block_on_wait(&mut k, root).unwrap(),
        b"provider:1:continued"
    );
    assert!(block_on_wait(&mut k, stopped).is_ok());
    assert_eq!(call(&mut k, sid, "log", b"").unwrap(), b"continued\n");
    assert_eq!(k.snapshot(bid).unwrap().phase, Phase::Running);
    assert_eq!(k.snapshot(sid).unwrap().phase, Phase::Running);
    assert_eq!(
        call(&mut k, bid, "record", b"after").unwrap(),
        b"provider:1:after"
    );
    assert_eq!(call(&mut k, bid, "log", b"").unwrap(), b"after\n");
    assert_eq!(call(&mut k, sid, "count", b"").unwrap(), 1u32.to_le_bytes());
}

#[test]
fn stop_refuses_live_consumers_then_allows_the_provider() {
    let mut k = Kernel::new(Limits::default()).unwrap();
    let (pid, cid) = {
        let bytes = component("");
        let provider = k.install(provider_manifest("p"), &bytes).unwrap();
        let consumer = k.install(consumer_manifest("c", false), &bytes).unwrap();
        let pid = activate(&mut k, vec![spec("p", provider)]).unwrap()[0];
        let cid = activate(
            &mut k,
            vec![InstanceSpec::new("c", consumer).bind("dep", BindingTarget::Existing(pid))],
        )
        .unwrap()[0];
        (pid, cid)
    };
    assert_eq!(k.stop(pid).unwrap_err(), Error::HasConsumers(vec![cid]));
    assert_eq!(k.snapshot(pid).unwrap().phase, Phase::Running);
    assert!(stop(&mut k, cid).is_ok());
    assert!(stop(&mut k, pid).is_ok());
    assert!(stop(&mut k, pid).is_ok());
}

#[test]
fn rollback_attributes_primary_and_cleanup_errors_without_history() {
    let mut k = Kernel::new(Limits { max_history: 0, ..Limits::default() }).unwrap();
    let provider = k.install(provider_manifest("p"), &component("stop-error")).unwrap();
    let consumer = k.install(consumer_manifest("c", false), &component("init-fail")).unwrap();
    for (bad, ready) in [("left", "right"), ("right", "left")] {
        let error = activate(&mut k, vec![
            spec(bad, consumer).bind("dep", BindingTarget::Batch(ready.into())),
            spec(ready, provider),
        ]).unwrap_err();
        let Error::ActivationFailed { at: ActivationSite::Init(instance), cause, cleanup } = error else {
            panic!("expected initialization failure: {error:?}");
        };
        assert_eq!(instance.name, bad);
        assert_eq!(*cause, Error::Application(b"init failed".to_vec()));
        let [failure] = cleanup.as_slice() else { panic!("expected one cleanup error: {cleanup:?}") };
        assert_eq!(failure.instance.name, ready);
        assert_ne!(failure.instance.id, instance.id);
        assert_eq!(failure.error, Error::Application(b"stop failed".to_vec()));
        assert!(k.instances().is_empty());
    }
}

#[test]
fn insufficient_initial_guest_memory_is_an_instantiation_failure() {
    let mut k = Kernel::new(Limits { memory_bytes: 1, ..Limits::default() }).unwrap();
    let artifact = k.install(provider_manifest("p"), &component("")).unwrap();
    let error = activate(&mut k, vec![spec("small-store", artifact)]).unwrap_err();
    let Error::ActivationFailed { at: ActivationSite::Instantiate(instance), cleanup, .. } = error else {
        panic!("expected instantiation failure: {error:?}");
    };
    assert_eq!(instance.name, "small-store");
    assert_eq!(k.snapshot(instance.id).unwrap().name, "small-store");
    assert!(cleanup.is_empty());
}

#[test]
fn stop_application_error_releases_store_and_is_faulted() {
    let mut k = Kernel::new(Limits::default()).unwrap();
    let artifact = k
        .install(provider_manifest("p"), &component("stop-error"))
        .unwrap();
    let id = activate(&mut k, vec![spec("p", artifact)]).unwrap()[0];
    assert_eq!(call(&mut k, id, "record", b"x").unwrap(), b"provider:1:x");
    assert_eq!(
        stop(&mut k, id).unwrap_err(),
        Error::Application(b"stop failed".to_vec())
    );
    let snap = k.snapshot(id).unwrap();
    assert_eq!(snap.phase, Phase::Ended);
    assert_eq!(snap.termination, Some(Termination::Faulted));
    assert_eq!(snap.resource_handles, 0);
    assert_eq!(k.capability(id, "echo").unwrap_err(), Error::NotReady);
}

#[test]
fn duplicate_name_history_and_ended_binding_are_strict() {
    let mut k = Kernel::new(Limits {
        max_history: 1,
        ..Limits::default()
    })
    .unwrap();
    let artifact = k.install(provider_manifest("p"), &component("")).unwrap();
    let first = activate(&mut k, vec![spec("same", artifact)]).unwrap()[0];
    let old = k.capability(first, "echo").unwrap();
    assert_eq!(
        activate(&mut k, vec![spec("same", artifact)]).unwrap_err(),
        Error::DuplicateInstance("same".into())
    );
    assert!(stop(&mut k, first).is_ok());
    assert_eq!(k.capability(first, "echo").unwrap_err(), Error::NotReady);
    assert_eq!(
        k.submit(&old, "record", vec![]).unwrap_err(),
        Error::Revoked
    );
    let second = activate(&mut k, vec![spec("other", artifact)]).unwrap()[0];
    assert!(stop(&mut k, second).is_ok());
    assert_eq!(k.snapshot(first).unwrap_err(), Error::UnknownInstance);
    assert_eq!(k.snapshot(second).unwrap().phase, Phase::Ended);
    assert_eq!(
        k.submit(&old, "record", vec![]).unwrap_err(),
        Error::Revoked
    );
    let consumer = k
        .install(consumer_manifest("c", true), &component(""))
        .unwrap();
    assert_eq!(
        activate(
            &mut k,
            vec![InstanceSpec::new("c", consumer).bind("dep", BindingTarget::Existing(second))]
        )
        .unwrap_err(),
        Error::Revoked
    );
}

#[test]
fn old_handle_cannot_reach_the_next_generation() {
    let mut k = Kernel::new(Limits::default()).unwrap();
    let artifact = k.install(provider_manifest("p"), &component("")).unwrap();
    let id = activate(&mut k, vec![spec("p", artifact)]).unwrap()[0];
    let old = k.capability(id, "echo").unwrap();
    assert!(stop(&mut k, id).is_ok());
    let new = activate(&mut k, vec![spec("p2", artifact)]).unwrap()[0];
    assert_ne!(id, new);
    assert_eq!(
        k.submit(&old, "record", vec![]).unwrap_err(),
        Error::Revoked
    );
    assert_eq!(call(&mut k, new, "count", b"").unwrap(), 0u32.to_le_bytes());
}

#[test]
fn init_trap_faults_activation_without_calling_stop_on_a_broken_guest() {
    let mut k = Kernel::new(Limits {
        fuel_yield_interval: 1,
        ..Limits::default()
    })
    .unwrap();
    let artifact = k
        .install(provider_manifest("init"), &component("init-trap"))
        .unwrap();
    let activation = k.activate(vec![spec("init", artifact)]).unwrap();
    assert!(poll_until(
        &mut k,
        |kernel| kernel.instances().iter().any(|entry| {
            entry.name == "init" && entry.phase == Phase::Initializing && entry.in_flight
        }),
        50_000
    ));
    let id = k.instances()[0].id;
    assert_eq!(
        k.unload_artifact(artifact),
        Err(Error::ArtifactInUse {
            artifact,
            instances: vec![id],
        })
    );
    let result = block_on_wait(&mut k, activation);
    let Err(Error::ActivationFailed { at: ActivationSite::Init(instance), cause, cleanup }) = result else {
        panic!("expected activation failure, got {result:?}");
    };
    assert_eq!(instance.id, id);
    assert_eq!(instance.name, "init");
    assert!(cleanup.is_empty(), "{cleanup:?}");
    assert!(matches!(
        *cause,
        Error::Fault {
            kind: FaultKind::Trap,
            ..
        }
    ));
    let snap = k
        .instances()
        .into_iter()
        .find(|item| item.name == "init")
        .unwrap();
    assert_eq!(snap.phase, Phase::Ended);
    assert_eq!(snap.termination, Some(Termination::Faulted));
    assert_eq!(snap.resource_handles, 0);
    k.unload_artifact(artifact).unwrap();
    assert_eq!(k.snapshot(id).unwrap().termination, Some(Termination::Faulted));
}

#[test]
fn component_byte_limit_and_abi_mismatch_are_admission_errors() {
    let bytes = component("");
    let undersized = Limits {
        max_component_bytes: bytes.len() - 1,
        ..Limits::default()
    };
    let mut k = Kernel::new(undersized).unwrap();
    assert_eq!(
        k.install(provider_manifest("p"), &bytes).unwrap_err(),
        Error::PayloadTooLarge {
            limit: bytes.len() - 1,
            actual: bytes.len()
        }
    );
    let exact = Limits {
        max_component_bytes: bytes.len(),
        ..Limits::default()
    };
    assert!(
        Kernel::new(exact)
            .unwrap()
            .install(provider_manifest("p"), &bytes)
            .is_ok()
    );

    let mut k = Kernel::new(Limits::default()).unwrap();
    assert!(matches!(
        k.install(provider_manifest("bad"), b"not wasm"),
        Err(Error::ComponentCompile(_))
    ));
    let missing = wat::parse_str("(component)").unwrap();
    assert_eq!(&missing[..4], b"\0asm");
    assert_eq!(missing[4], 0x0d, "expected a component binary");
    let missing_error = k
        .install(provider_manifest("missing"), &missing)
        .unwrap_err();
    assert!(
        matches!(missing_error, Error::ComponentAbiMismatch(_)),
        "{missing_error}"
    );
    let wrong = wat::parse_str(
        r#"(component
            (core module $m
                (func (export "f") (result i32) i32.const 0)
            )
            (core instance $i (instantiate $m))
            (func (export "wrong") (result s32) (canon lift (core func $i "f")))
        )"#,
    )
    .unwrap();
    assert_eq!(wrong[4], 0x0d);
    let wrong_error = k.install(provider_manifest("wrong"), &wrong).unwrap_err();
    assert!(matches!(wrong_error, Error::ComponentAbiMismatch(_)), "{wrong_error}");
}

#[test]
fn instance_limit_and_invalid_limits_are_distinct() {
    assert!(matches!(
        Kernel::new(Limits {
            max_instances: 0,
            ..Limits::default()
        }),
        Err(Error::InvalidLimits(_))
    ));
    assert!(matches!(
        Kernel::new(Limits {
            fuel: 10,
            fuel_yield_interval: 11,
            ..Limits::default()
        }),
        Err(Error::InvalidLimits(_))
    ));
    let mut k = Kernel::new(Limits {
        max_instances: 1,
        ..Limits::default()
    })
    .unwrap();
    let artifact = k.install(provider_manifest("p"), &component("")).unwrap();
    assert!(activate(&mut k, vec![spec("one", artifact)]).is_ok());
    assert_eq!(
        activate(&mut k, vec![spec("two", artifact)]).unwrap_err(),
        Error::ResourceLimit("instances".into())
    );
}

#[test]
fn unload_waits_for_every_instance_sharing_an_artifact() {
    let mut k = Kernel::new(Limits::default()).unwrap();
    let artifact = k.install(provider_manifest("shared"), &component("")).unwrap();
    let ids = activate(&mut k, vec![spec("first", artifact), spec("second", artifact)]).unwrap();
    let stopping = k.stop(ids[0]).unwrap();
    assert_eq!(
        k.unload_artifact(artifact),
        Err(Error::ArtifactInUse {
            artifact,
            instances: ids.clone(),
        })
    );
    block_on_wait(&mut k, stopping).unwrap();
    assert_eq!(
        k.unload_artifact(artifact),
        Err(Error::ArtifactInUse {
            artifact,
            instances: vec![ids[1]],
        })
    );
    assert_eq!(
        call(&mut k, ids[1], "record", b"still-running").unwrap(),
        b"provider:1:still-running"
    );
    stop(&mut k, ids[1]).unwrap();
    k.unload_artifact(artifact).unwrap();
    assert_eq!(k.unload_artifact(artifact), Err(Error::UnknownArtifact));
    for id in ids {
        assert_eq!(k.snapshot(id).unwrap().termination, Some(Termination::Clean));
        assert_eq!(k.instance_manifest(id).unwrap().id, "shared");
    }
}

fn block_on_wait<T>(k: &mut Kernel, op: ostler::Operation<T>) -> ostler::Result<T> {
    futures::executor::block_on(wait(k, op))
}
