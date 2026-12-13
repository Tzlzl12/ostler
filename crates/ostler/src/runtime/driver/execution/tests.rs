//! Inject an import between a real Guest completion and its Driver commit.
//! Synchronous WIT cannot normally leave a request in flight at that point.

use super::*;
use crate::astra_sdk_build as build;
use futures::{FutureExt, StreamExt, executor::block_on, task::noop_waker_ref};
use ostler_build::{BuildOptions, componentize};
use std::{future::Future, pin::pin, sync::LazyLock};

struct Frozen(Instant);
impl Clock for Frozen {
    fn now(&self) -> Instant {
        self.0
    }
    fn sleep_until(&self, _: Instant) -> BoxFuture<'static, ()> {
        Box::pin(std::future::pending())
    }
}

static GUESTS: LazyLock<(Engine, Component, Component)> = LazyLock::new(|| {
    build::build_guests();
    let engine = Engine::new().unwrap();
    let compile = |name| {
        let bytes = componentize(&build::guest(name), &BuildOptions::default()).unwrap();
        engine.compile(&bytes).unwrap()
    };
    (engine.clone(), compile("provider"), compile("consumer"))
});

fn drive<T>(core: &mut Core, request: impl Future<Output = T>) -> T {
    let mut request = pin!(request);
    block_on(poll_fn(|cx| {
        if let Poll::Ready(value) = request.as_mut().poll(cx) {
            return Poll::Ready(value);
        }
        assert!(core.turn(cx).is_pending());
        Poll::Pending
    }))
}

fn setup(
    calls: usize, instances: usize,
) -> (Runtime, Driver, Instance, Instance, ObservationReceiver) {
    let (engine, provider, consumer) = &*GUESTS;
    let mut config = RuntimeConfig::new(Arc::new(Frozen(Instant::now())));
    let (tx, rx) = observation_channel(Default::default()).unwrap();
    config.observation = Some(tx);
    config.limits.instances.max_instances = instances;
    config.limits.admission.max_external_calls = calls;
    let (runtime, mut driver) = engine.runtime(config).unwrap();
    let core = driver.core.as_mut().unwrap();
    let store = drive(core, runtime.start(provider)).unwrap();
    let builder = runtime
        .instantiate(consumer)
        .bind("ro", &store)
        .unwrap()
        .bind("rw", &store)
        .unwrap();
    let probe = drive(core, builder.start()).unwrap();
    (runtime, driver, store, probe, rx)
}

fn channel(core: &Core, work: &Work) -> Channel {
    let Slot::Active(active) = &core.entries[&work.id].slot else {
        panic!()
    };
    Channel {
        caller: work.id,
        serial: work.serial,
        tx: core.bridge.clone(),
        ticket: active.ticket.clone(),
        identifier: 64,
        payload: 64,
    }
}

fn capability(name: &str, version: &str) -> CapabilityId {
    CapabilityId::new(&crate::ContractLimits::default(), name, version).unwrap()
}

// XA-T32/35. Real trap, mailbox, business permit and instance admission.
#[test]
fn trap_retains_reply_budget_permit_and_slot_until_mailbox_drains() {
    let (runtime, mut driver, store, probe, mut rx) = setup(1, 2);
    let core = driver.core.as_mut().unwrap();
    let cx = &mut Context::from_waker(noop_waker_ref());
    let cap = capability("store", "1.0.0+one");
    let mut root = pin!(store.call(&cap, "read-key", br#"["trap"]"#.to_vec()));
    assert!(root.as_mut().poll(cx).is_pending());
    core.accept(core.port.pop().unwrap(), cx).unwrap();
    let work = block_on(core.works.next()).unwrap();
    let serial = work.serial;
    let mut reply = channel(core, &work).is_bound("x".into());
    core.complete(work).unwrap();
    assert!(!core.settle_residual().unwrap());
    // EO-T41. Detection precedes release of the outstanding request.
    let snapshot = core.snapshot();
    assert_eq!(snapshot.usage.instances, 2);
    assert_eq!(snapshot.instances.len(), 1);
    assert_eq!(snapshot.instances[0].info.id(), probe.id());
    assert_eq!(snapshot.usage.internal_requests, 1);
    let mut faults = Vec::new();
    while let Some(Some(event)) = rx.recv().now_or_never() {
        match event.kind {
            EventKind::FaultDetected {
                id,
                execution,
                kind,
            } => faults.push((id, execution, kind)),
            EventKind::InstanceTerminated { .. } => panic!("premature termination"),
            _ => {}
        }
    }
    assert_eq!(faults, [(store.id(), Some(serial), FaultKind::WasmTrap)]);
    assert!(core.entry(store.id()).is_err());
    assert!(core.budgets.contains_key(&serial));
    assert!(root.as_mut().poll(cx).is_pending());
    let other = capability("probe", "1.0.0-rc.1+guest");
    let mut waiter = pin!(probe.call(&other, "exercise", b"[1]".to_vec()));
    assert!(waiter.as_mut().poll(cx).is_pending());
    assert!(core.port.pop().is_none());
    let batch = ActivationBatch::new()
        .add(BatchKey::new("more").unwrap(), InstanceSpec::new(&GUESTS.1))
        .unwrap();
    assert!(matches!(
        core.plan(batch),
        Err(Rejection::InstanceLimit(LimitViolation {
            resource: LimitResource::Instances,
            limit: 2,
            observed: ObservedAmount::Exact(3)
        }))
    ));
    let msg = core.internal.try_recv().unwrap();
    core.route(msg, cx).unwrap();
    assert!(matches!(
        reply.as_mut().poll(cx),
        Poll::Ready(Ok(Err(GuestError::Unavailable)))
    ));
    assert!(core.settle_residual().unwrap());
    assert_eq!(core.snapshot().usage.instances, 1);
    let mut terminated = Vec::new();
    while let Some(Some(event)) = rx.recv().now_or_never() {
        match event.kind {
            EventKind::FaultDetected { .. } => panic!("duplicate detection"),
            EventKind::InstanceTerminated { id } => terminated.push(id),
            _ => {}
        }
    }
    assert_eq!(terminated, [store.id()]);
    assert!(!core.budgets.contains_key(&serial));
    assert!(!core.entries.contains_key(&store.id()));
    let Poll::Ready(Err(CallError::ExecutionFault(summary))) = root.as_mut().poll(cx) else {
        panic!()
    };
    assert_eq!(summary.fault.kind, FaultKind::WasmTrap);
    assert!(waiter.as_mut().poll(cx).is_pending());
    assert!(matches!(core.port.pop(), Some(Command::Call(..))));
    drive(core, runtime.start(&GUESTS.1)).unwrap();
}

#[derive(Clone, Copy)]
enum Scenario {
    Queued,
    Running,
    Grandchild,
    Duplicate,
    Safe,
}

// XA-T28/31/33/34/38. Exercise the Driver with contradictory endpoints.
#[test]
fn outstanding_child_requires_consistent_parent_and_exclusive_ticket() {
    for scenario in [
        Scenario::Queued,
        Scenario::Running,
        Scenario::Grandchild,
        Scenario::Duplicate,
        Scenario::Safe,
    ] {
        let (runtime, mut driver, store, probe, _rx) = setup(2, 3);
        let core = driver.core.as_mut().unwrap();
        let leaf = matches!(scenario, Scenario::Grandchild)
            .then(|| drive(core, runtime.start(&GUESTS.1)).unwrap());
        let cx = &mut Context::from_waker(noop_waker_ref());
        let cap = capability("probe", "1.0.0-rc.1+guest");
        // Malformed arguments give a Safe return without entering any import.
        let mut root = pin!(probe.call(&cap, "exercise", vec![]));
        assert!(root.as_mut().poll(cx).is_pending());
        core.accept(core.port.pop().unwrap(), cx).unwrap();
        let mut work = block_on(core.works.next()).unwrap();
        assert!(work.outcome.is_ok());
        let target = capability("store", "1.0.0+one");
        let mut blocker = pin!(store.call(&target, "read-key", br#"["current"]"#.to_vec()));
        if matches!(scenario, Scenario::Queued) {
            assert!(blocker.as_mut().poll(cx).is_pending());
            core.accept(core.port.pop().unwrap(), cx).unwrap();
        }
        let mut bridge = channel(core, &work);
        let mut reply = bridge.call("rw".into(), "write".into(), b"[42]".to_vec());
        let msg = core.internal.try_recv().unwrap();
        let serial = msg.serial;
        core.route(msg, cx).unwrap();
        if let Some(leaf) = leaf {
            let mut child = block_on(core.works.next()).unwrap();
            let Slot::Active(active) = &core.entries[&store.id()].slot else {
                panic!()
            };
            let mut scope = active.scope;
            scope.depth += 1;
            // The SDK provider has no imports. Inject the grandchild at
            // enqueue, after authorization, retaining the real reply guard.
            let lost = channel(core, &child).call("leaf".into(), "write".into(), b"[7]".to_vec());
            let Request::Call(_, method, payload, tx) = core.internal.try_recv().unwrap().request
            else {
                panic!()
            };
            let call = Call {
                capability: target.clone(),
                method,
                payload,
            };
            core.enqueue(
                leaf.id(),
                Pending {
                    scope,
                    call,
                    reply: Destination::Child(tx),
                },
                cx,
            )
            .unwrap();
            drop(lost);
            child.outcome = Err(Fault::new(FaultKind::WasmTrap, "child", 64));
            core.complete(child).unwrap();
            assert!(!core.settle_residual().unwrap());
            assert!(reply.as_mut().poll(cx).is_pending());
            assert!(matches!(
                bridge.is_bound("rw".into()).as_mut().poll(cx),
                Poll::Ready(Err(_))
            ));
            let grandchild = block_on(core.works.next()).unwrap();
            assert_eq!(grandchild.id, leaf.id());
            assert!(matches!(&grandchild.outcome, Ok((_, Ok(v))) if v == b"7"));
            core.complete(grandchild).unwrap();
            assert!(core.settle_residual().unwrap());
            assert!(matches!(
                reply.as_mut().poll(cx),
                Poll::Ready(Ok(Err(GuestError::ProviderFault)))
            ));
            core.complete(work).unwrap();
            continue;
        }
        if matches!(scenario, Scenario::Duplicate) {
            let (tx, _rx) = oneshot::channel();
            let request = Request::Excess(Sender(tx, TicketGuard(bridge.ticket.clone())));
            assert!(
                core.route(
                    Internal {
                        caller: probe.id(),
                        serial,
                        request,
                        ticket: bridge.ticket
                    },
                    cx
                )
                .is_err()
            );
            continue;
        }
        if matches!(scenario, Scenario::Safe) {
            assert!(core.complete(work).is_err());
            assert!(!matches!(core.entries[&probe.id()].slot, Slot::Idle(_)));
            continue;
        }
        drop(reply);
        work.outcome = Err(Fault::new(FaultKind::WasmTrap, "injected", 64));
        core.complete(work).unwrap();
        assert!(!core.settle_residual().unwrap());
        assert!(root.as_mut().poll(cx).is_pending());
        let expected = match scenario {
            Scenario::Queued => {
                assert_eq!(core.entries[&store.id()].queue.len(), 1);
                assert!(core.prune(cx, &mut None));
                assert!(core.entries[&store.id()].queue.is_empty());
                b"0".as_slice()
            }
            Scenario::Running => {
                let Slot::Active(child) = &core.entries[&store.id()].slot else {
                    panic!()
                };
                assert_eq!(child.scope.root, Some(serial));
                let child = block_on(core.works.next()).unwrap();
                core.complete(child).unwrap();
                b"42".as_slice()
            }
            _ => unreachable!(),
        };
        assert!(core.settle_residual().unwrap());
        assert!(matches!(
            root.as_mut().poll(cx),
            Poll::Ready(Err(CallError::ExecutionFault(_)))
        ));
        assert_eq!(
            drive(
                core,
                store.call(&target, "read-key", br#"["current"]"#.to_vec())
            )
            .unwrap(),
            expected
        );
    }
}
