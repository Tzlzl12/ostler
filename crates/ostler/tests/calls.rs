mod support;

use std::{task::Context, time::Duration};

use futures::{executor::block_on, task::noop_waker};
use ostler::{
    BindingTarget, CancelResult, Error, FaultKind, InstanceId, InstanceSpec, Kernel, Limits, Phase,
    Termination,
};
use support::*;

fn slow() -> Limits {
    Limits {
        fuel: 500_000_000,
        fuel_yield_interval: 10_000,
        ..Limits::default()
    }
}

fn install_pair(k: &mut Kernel) -> (InstanceId, InstanceId) {
    let provider = k.install(provider_manifest("p"), &component("")).unwrap();
    let consumer = k
        .install(consumer_manifest("c", false), &component("forward"))
        .unwrap();
    let pid = activate(k, vec![spec("p", provider)]).unwrap()[0];
    let cid = activate(
        k,
        vec![InstanceSpec::new("c", consumer).bind("dep", BindingTarget::Existing(pid))],
    )
    .unwrap()[0];
    (pid, cid)
}

#[test]
fn cross_component_call_reaches_provider_log() {
    let mut k = Kernel::new(Limits::default()).unwrap();
    let (pid, cid) = install_pair(&mut k);
    assert_eq!(call(&mut k, cid, "record", b"x").unwrap(), b"provider:1:x");
    assert_eq!(call(&mut k, pid, "log", b"").unwrap(), b"x\n");
    assert_eq!(call(&mut k, pid, "count", b"").unwrap(), 1u32.to_le_bytes());
    assert_eq!(call(&mut k, pid, "log", b"").unwrap(), b"x\n");
}

#[test]
fn undeclared_resolve_cannot_reach_a_third_party() {
    let mut k = Kernel::new(Limits::default()).unwrap();
    let bytes = component("");
    let provider = k.install(provider_manifest("p"), &bytes).unwrap();
    let third = k.install(provider_manifest("t"), &bytes).unwrap();
    let consumer = k.install(consumer_manifest("c", false), &bytes).unwrap();
    let pid = activate(&mut k, vec![spec("p", provider)]).unwrap()[0];
    let tid = activate(&mut k, vec![spec("t", third)]).unwrap()[0];
    let cid = activate(
        &mut k,
        vec![InstanceSpec::new("c", consumer).bind("dep", BindingTarget::Existing(pid))],
    )
    .unwrap()[0];
    assert_eq!(
        call(&mut k, cid, "resolve-alias", b"third-party").unwrap(),
        b"not-bound:third-party"
    );
    assert_eq!(call(&mut k, tid, "log", b"").unwrap(), b"");
    assert_eq!(call(&mut k, pid, "log", b"").unwrap(), b"");
    assert_eq!(
        call(&mut k, cid, "resolve-alias", b"dep").unwrap(),
        b"provider:1:via-resolve"
    );
    assert_eq!(call(&mut k, pid, "log", b"").unwrap(), b"via-resolve\n");
    assert_eq!(call(&mut k, tid, "log", b"").unwrap(), b"");
}

#[test]
fn optional_unbound_resolve_is_absence_not_not_bound() {
    let mut k = Kernel::new(Limits::default()).unwrap();
    let consumer = k
        .install(consumer_manifest("o", true), &component(""))
        .unwrap();
    let id = activate(&mut k, vec![spec("o", consumer)]).unwrap()[0];
    assert_eq!(call(&mut k, id, "resolve-alias", b"dep").unwrap(), b"none");
}

#[test]
fn fifo_is_the_queue_order_before_the_first_drive() {
    let mut k = Kernel::new(Limits {
        queue_capacity: 4,
        ..Limits::default()
    })
    .unwrap();
    let artifact = k.install(provider_manifest("p"), &component("")).unwrap();
    let id = activate(&mut k, vec![spec("p", artifact)]).unwrap()[0];
    let handle = k.capability(id, "echo").unwrap();
    let mut ops = Vec::new();
    for payload in [b"a".as_slice(), b"b", b"c", b"d"] {
        ops.push(k.submit(&handle, "record", payload.to_vec()).unwrap());
    }
    assert_eq!(ops[2].cancel(), CancelResult::QueuedCancelled);
    block_on(k.drive());
    assert_eq!(block_on(ops.remove(0).wait()).unwrap(), b"provider:1:a");
    assert_eq!(block_on(ops.remove(0).wait()).unwrap(), b"provider:2:b");
    assert_eq!(block_on(ops.remove(0).wait()), Err(Error::Cancelled));
    assert_eq!(block_on(ops.remove(0).wait()).unwrap(), b"provider:3:d");
    assert_eq!(call(&mut k, id, "log", b"").unwrap(), b"a\nb\nd\n");
    assert_eq!(call(&mut k, id, "count", b"").unwrap(), 3u32.to_le_bytes());
}

#[test]
fn cancel_reclaims_capacity_without_snapshot_completing_it() {
    let mut k = Kernel::new(Limits {
        queue_capacity: 2,
        ..Limits::default()
    })
    .unwrap();
    let artifact = k.install(provider_manifest("p"), &component("")).unwrap();
    let id = activate(&mut k, vec![spec("p", artifact)]).unwrap()[0];
    let handle = k.capability(id, "echo").unwrap();
    let first = k.submit(&handle, "record", b"a".to_vec()).unwrap();
    let second = k.submit(&handle, "record", b"b".to_vec()).unwrap();
    assert!(matches!(
        k.submit(&handle, "record", b"c".to_vec()),
        Err(Error::QueueFull)
    ));
    assert_eq!(second.cancel(), CancelResult::QueuedCancelled);
    assert_eq!(k.snapshot(id).unwrap().queued, 1);
    let waker = noop_waker();
    let mut context = Context::from_waker(&waker);
    let mut waiting = std::pin::pin!(second.wait());
    assert!(waiting.as_mut().poll(&mut context).is_pending());
    let third = k.submit(&handle, "record", b"c".to_vec()).unwrap();
    assert_eq!(k.snapshot(id).unwrap().queued, 2);
    block_on(k.drive());
    assert_eq!(block_on(first.wait()).unwrap(), b"provider:1:a");
    assert_eq!(block_on(waiting), Err(Error::Cancelled));
    assert_eq!(block_on(third.wait()).unwrap(), b"provider:2:c");
    assert_eq!(call(&mut k, id, "log", b"").unwrap(), b"a\nc\n");
}

#[test]
fn in_flight_root_does_not_consume_queue_capacity() {
    let mut k = Kernel::new(Limits {
        queue_capacity: 1,
        ..slow()
    })
    .unwrap();
    let artifact = k.install(provider_manifest("p"), &component("")).unwrap();
    let id = activate(&mut k, vec![spec("p", artifact)]).unwrap()[0];
    let handle = k.capability(id, "echo").unwrap();
    let running = k
        .submit(&handle, "burn", 1_000_000u64.to_le_bytes().to_vec())
        .unwrap();
    assert!(poll_until(
        &mut k,
        |kernel| kernel.snapshot(id).unwrap().in_flight,
        20_000
    ));
    assert_eq!(k.snapshot(id).unwrap().queued, 0);
    let queued = k.submit(&handle, "record", b"after".to_vec()).unwrap();
    assert!(matches!(
        k.submit(&handle, "record", b"full".to_vec()),
        Err(Error::QueueFull)
    ));
    assert_eq!(block_on(wait(&mut k, running)).unwrap().len(), 8);
    assert_eq!(block_on(wait(&mut k, queued)).unwrap(), b"provider:1:after");
}

#[test]
fn busy_is_observed_after_provider_is_in_flight_and_caller_stays_running() {
    let mut k = Kernel::new(slow()).unwrap();
    let (pid, cid) = install_pair(&mut k);
    let provider = k.capability(pid, "echo").unwrap();
    let long = k
        .submit(&provider, "burn", 2_000_000u64.to_le_bytes().to_vec())
        .unwrap();
    assert!(
        poll_until(
            &mut k,
            |kernel| kernel.snapshot(pid).unwrap().in_flight,
            20_000
        ),
        "provider did not become in_flight before the nested submit"
    );
    let nested = k
        .submit(&k.capability(cid, "echo").unwrap(), "record", b"x".to_vec())
        .unwrap();
    assert_eq!(block_on(wait(&mut k, nested)), Err(Error::Busy));
    assert_eq!(k.snapshot(cid).unwrap().phase, Phase::Running);
    assert_eq!(k.snapshot(pid).unwrap().phase, Phase::Running);
    assert_eq!(block_on(wait(&mut k, long)).unwrap().len(), 8);
    assert_eq!(call(&mut k, pid, "log", b"").unwrap(), b"");
}

#[test]
fn fuel_exhaustion_is_execution_budget_not_success() {
    let mut k = Kernel::new(Limits {
        fuel: 8_000,
        fuel_yield_interval: 1_000,
        ..Limits::default()
    })
    .unwrap();
    let artifact = k.install(provider_manifest("p"), &component("")).unwrap();
    let id = activate(&mut k, vec![spec("p", artifact)]).unwrap()[0];
    let result = call(&mut k, id, "burn", &50_000_000u64.to_le_bytes());
    assert!(matches!(
        result,
        Err(Error::Fault { instance, kind: FaultKind::ExecutionBudget, .. }) if instance == id
    ));
    let snap = k.snapshot(id).unwrap();
    assert_eq!(snap.phase, Phase::Ended);
    assert_eq!(snap.termination, Some(Termination::Faulted));
    assert_eq!(snap.resource_handles, 0);
}

#[test]
fn zero_deadline_does_not_enter_guest_or_block_activation() {
    let limits = Limits {
        call_timeout: Duration::ZERO,
        ..Limits::default()
    };
    let mut k = Kernel::new(limits).unwrap();
    let artifact = k.install(provider_manifest("p"), &component("")).unwrap();
    let id = activate(&mut k, vec![spec("p", artifact)]).unwrap()[0];
    let op = k
        .submit(&k.capability(id, "echo").unwrap(), "panic", vec![])
        .unwrap();
    assert_eq!(block_on(wait(&mut k, op)), Err(Error::DeadlineExceeded));
    let snap = k.snapshot(id).unwrap();
    assert_eq!(snap.phase, Phase::Running);
    assert_eq!(snap.termination, None);
    assert_eq!(snap.resource_handles, 0);
    assert!(stop(&mut k, id).is_ok());
    let ended = k.snapshot(id).unwrap();
    assert_eq!(ended.phase, Phase::Ended);
    assert_eq!(ended.termination, Some(Termination::Clean));
    assert_eq!(ended.resource_handles, 0);
}

#[test]
fn dropped_observer_still_runs_and_is_visible_in_provider_log() {
    let mut k = Kernel::new(Limits::default()).unwrap();
    let (pid, cid) = install_pair(&mut k);
    let op = k
        .submit(
            &k.capability(cid, "echo").unwrap(),
            "record",
            b"seen".to_vec(),
        )
        .unwrap();
    drop(op);
    block_on(k.drive());
    assert_eq!(call(&mut k, pid, "log", b"").unwrap(), b"seen\n");
    assert_eq!(call(&mut k, pid, "count", b"").unwrap(), 1u32.to_le_bytes());
    assert!(stop(&mut k, cid).is_ok());
    assert_eq!(k.snapshot(cid).unwrap().resource_handles, 0);
}

#[test]
fn dropped_drive_future_can_be_driven_again() {
    let mut k = Kernel::new(slow()).unwrap();
    let artifact = k.install(provider_manifest("p"), &component("")).unwrap();
    let id = activate(&mut k, vec![spec("p", artifact)]).unwrap()[0];
    let op = k
        .submit(
            &k.capability(id, "echo").unwrap(),
            "burn",
            1_000_000u64.to_le_bytes().to_vec(),
        )
        .unwrap();
    let mut saw_flight = false;
    for _ in 0..20_000 {
        {
            let mut drive = std::pin::pin!(k.drive());
            let waker = noop_waker();
            let mut context = Context::from_waker(&waker);
            let _ = drive.as_mut().poll(&mut context);
        }
        if k.snapshot(id).unwrap().in_flight {
            saw_flight = true;
            break;
        }
    }
    assert!(
        saw_flight,
        "bounded polls never observed an in-flight guest before the drive future was dropped"
    );
    assert_eq!(k.snapshot(id).unwrap().phase, Phase::Running);
    assert_eq!(block_on(wait(&mut k, op)).unwrap().len(), 8);
}

#[test]
fn already_started_cancel_does_not_stop_the_call() {
    let mut k = Kernel::new(slow()).unwrap();
    let artifact = k.install(provider_manifest("p"), &component("")).unwrap();
    let id = activate(&mut k, vec![spec("p", artifact)]).unwrap()[0];
    let op = k
        .submit(
            &k.capability(id, "echo").unwrap(),
            "burn",
            1_000_000u64.to_le_bytes().to_vec(),
        )
        .unwrap();
    assert!(poll_until(
        &mut k,
        |kernel| kernel.snapshot(id).unwrap().in_flight,
        20_000
    ));
    assert_eq!(op.cancel(), CancelResult::AlreadyStarted);
    assert_eq!(block_on(wait(&mut k, op)).unwrap().len(), 8);
    assert_eq!(k.snapshot(id).unwrap().phase, Phase::Running);
}

#[test]
fn dropping_kernel_is_driver_dropped_not_queued_cancel() {
    let mut k = Kernel::new(Limits::default()).unwrap();
    let artifact = k.install(provider_manifest("p"), &component("")).unwrap();
    let id = activate(&mut k, vec![spec("p", artifact)]).unwrap()[0];
    let op = k
        .submit(&k.capability(id, "echo").unwrap(), "record", b"x".to_vec())
        .unwrap();
    drop(k);
    assert_eq!(op.cancel(), CancelResult::Finished);
    assert_eq!(block_on(op.wait()), Err(Error::DriverDropped));
}

#[test]
fn trap_after_using_provider_isolates_only_the_caller() {
    let mut k = Kernel::new(Limits::default()).unwrap();
    let (pid, cid) = install_pair(&mut k);
    let handle = k.capability(cid, "echo").unwrap();
    let op = k.submit(&handle, "trap-after", vec![]).unwrap();
    let result = block_on(wait(&mut k, op));
    assert!(matches!(
        result,
        Err(Error::Fault { instance, kind: FaultKind::Trap, .. }) if instance == cid
    ));
    let caller = k.snapshot(cid).unwrap();
    assert_eq!(caller.phase, Phase::Ended);
    assert_eq!(caller.termination, Some(Termination::Faulted));
    assert_eq!(caller.resource_handles, 0);
    assert_eq!(k.capability(cid, "echo").unwrap_err(), Error::NotReady);
    assert_eq!(
        k.submit(&handle, "record", vec![]).unwrap_err(),
        Error::Revoked
    );
    assert_eq!(call(&mut k, pid, "log", b"").unwrap(), b"before-trap\n");
    assert_eq!(
        call(&mut k, pid, "record", b"still").unwrap(),
        b"provider:2:still"
    );
    assert_eq!(k.snapshot(pid).unwrap().phase, Phase::Running);
}

#[test]
fn same_artifact_instances_have_independent_counters() {
    let mut k = Kernel::new(Limits::default()).unwrap();
    let artifact = k.install(provider_manifest("p"), &component("")).unwrap();
    let first = activate(&mut k, vec![spec("one", artifact)]).unwrap()[0];
    let second = activate(&mut k, vec![spec("two", artifact)]).unwrap()[0];
    assert_eq!(
        call(&mut k, first, "record", b"a").unwrap(),
        b"provider:1:a"
    );
    assert_eq!(
        call(&mut k, second, "record", b"b").unwrap(),
        b"provider:1:b"
    );
    assert_eq!(call(&mut k, first, "log", b"").unwrap(), b"a\n");
    assert_eq!(call(&mut k, second, "log", b"").unwrap(), b"b\n");
    assert_eq!(
        call(&mut k, first, "record", b"c").unwrap(),
        b"provider:2:c"
    );
    assert_eq!(
        call(&mut k, second, "count", b"").unwrap(),
        1u32.to_le_bytes()
    );
}

#[test]
fn held_resolves_obey_max_resource_handles() {
    let mut k = Kernel::new(Limits {
        max_resource_handles: 2,
        ..Limits::default()
    })
    .unwrap();
    let provider = k.install(provider_manifest("p"), &component("")).unwrap();
    let consumer = k
        .install(consumer_manifest("c", false), &component(""))
        .unwrap();
    let pid = activate(&mut k, vec![spec("p", provider)]).unwrap()[0];
    let cid = activate(
        &mut k,
        vec![InstanceSpec::new("c", consumer).bind("dep", BindingTarget::Existing(pid))],
    )
    .unwrap()[0];
    assert_eq!(call(&mut k, cid, "hold", &[2]).unwrap(), 2u32.to_le_bytes());
    assert_eq!(k.snapshot(cid).unwrap().resource_handles, 2);
    assert_eq!(
        call(&mut k, cid, "hold", &[1]).unwrap_err(),
        Error::ResourceLimit("guest capability resources".into())
    );
    assert_eq!(k.snapshot(cid).unwrap().resource_handles, 2);
    assert_eq!(call(&mut k, pid, "log", b"").unwrap(), b"");
    assert_eq!(
        call(&mut k, cid, "drop-held", b"").unwrap(),
        0u32.to_le_bytes()
    );
    assert_eq!(k.snapshot(cid).unwrap().resource_handles, 0);
}

#[test]
fn nested_call_budget_zero_rejects_before_provider_side_effects() {
    let mut k = Kernel::new(Limits {
        max_nested_calls: 0,
        ..Limits::default()
    })
    .unwrap();
    let (pid, cid) = install_pair(&mut k);
    assert_eq!(
        call(&mut k, cid, "record", b"x").unwrap_err(),
        Error::ResourceLimit("guest capability resources".into())
    );
    assert_eq!(call(&mut k, pid, "log", b"").unwrap(), b"");
    assert_eq!(call(&mut k, pid, "count", b"").unwrap(), 0u32.to_le_bytes());
    assert_eq!(k.snapshot(cid).unwrap().phase, Phase::Running);
    assert_eq!(k.snapshot(pid).unwrap().phase, Phase::Running);
}

#[test]
fn local_and_remote_payload_limits_stay_distinct() {
    let bytes = component("");
    let limited = Limits {
        max_payload_bytes: 4,
        max_method_bytes: 4,
        ..Limits::default()
    };
    let mut k = Kernel::new(limited).unwrap();
    let artifact = k.install(provider_manifest("p"), &bytes).unwrap();
    let id = activate(&mut k, vec![spec("p", artifact)]).unwrap()[0];
    let handle = k.capability(id, "echo").unwrap();
    assert_eq!(
        k.submit(&handle, "echo", b"12345".to_vec()).unwrap_err(),
        Error::PayloadTooLarge {
            limit: 4,
            actual: 5
        }
    );
    assert_eq!(
        k.submit(&handle, "record-x", vec![]).unwrap_err(),
        Error::PayloadTooLarge {
            limit: 4,
            actual: 8
        }
    );
    assert_eq!(call(&mut k, id, "echo", b"ok").unwrap(), b"ok");
    assert_eq!(call(&mut k, id, "log", b"").unwrap(), b"");

    let response = Limits {
        max_payload_bytes: 10,
        ..Limits::default()
    };
    let mut k = Kernel::new(response).unwrap();
    let artifact = k.install(provider_manifest("p"), &bytes).unwrap();
    let id = activate(&mut k, vec![spec("p", artifact)]).unwrap()[0];
    assert_eq!(
        call(&mut k, id, "large", b"").unwrap_err(),
        Error::PayloadTooLarge {
            limit: 10,
            actual: 100_000
        }
    );
    assert_eq!(
        call(&mut k, id, "large-error", b"").unwrap_err(),
        Error::PayloadTooLarge {
            limit: 10,
            actual: 100_000
        }
    );
    assert_eq!(
        call(&mut k, id, "application-error", b"nope").unwrap_err(),
        Error::Application(b"nope".to_vec())
    );
    assert_eq!(
        call(&mut k, id, "remote-size", b"").unwrap_err(),
        Error::RemotePayloadTooLarge
    );
}

#[test]
fn method_limit_does_not_reject_a_longer_declared_alias() {
    let limits = Limits {
        max_method_bytes: 6,
        ..Limits::default()
    };
    let mut k = Kernel::new(limits).unwrap();
    let bytes = component("");
    let provider = k.install(provider_manifest("p"), &bytes).unwrap();
    let alias = "a".repeat(128);
    let mut manifest = consumer_manifest("c", false);
    let dependency = manifest.dependencies.remove("dep").expect("dep");
    manifest.dependencies.insert(alias.clone(), dependency);
    for provided in manifest.provides.values_mut() {
        for command in provided.commands.values_mut() {
            for reference in &mut command.dependencies {
                if reference == "dep" {
                    *reference = alias.clone();
                }
            }
        }
    }
    let consumer = k.install(manifest, &bytes).unwrap();
    let pid = activate(&mut k, vec![spec("p", provider)]).unwrap()[0];
    let cid = activate(
        &mut k,
        vec![InstanceSpec::new("c", consumer).bind(&alias, BindingTarget::Existing(pid))],
    )
    .unwrap()[0];
    let handle = k.capability(cid, "echo").unwrap();
    assert_eq!(
        k.submit(&handle, "record+", vec![]).unwrap_err(),
        Error::PayloadTooLarge {
            limit: 6,
            actual: 7
        }
    );
    assert_eq!(call(&mut k, pid, "log", b"").unwrap(), b"");
    assert_eq!(
        call(&mut k, cid, "x", alias.as_bytes()).unwrap(),
        b"provider:1:via-resolve"
    );
    assert_eq!(call(&mut k, pid, "log", b"").unwrap(), b"via-resolve\n");
}
