//! Scheduling waits park on `changed` until a real release, reservation end, or cancel.
//! Probes use `is_idle` so a test `try_lock` drop is not mistaken for a product wake.

use std::{
    collections::{BTreeMap, VecDeque},
    future::Future,
    pin::{Pin, pin},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

use semver::Version;

use super::{
    Kernel,
    artifact::ArtifactId,
    calls::{InvocationScope, Request, Target},
    lifecycle::Reservation,
    slot::ExecutionSlot,
    state::{Entry, InstanceId, InstanceOrigin, Phase},
};
use crate::{
    CancelResult, Error, Limits, Manifest, Result,
    manifest::{CommandDecl, Dependency, ProvidedCapability},
    operation::Completion,
};

struct Counts(AtomicUsize);

impl Wake for Counts {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn counter() -> (Arc<Counts>, Waker) {
    let counts = Arc::new(Counts(AtomicUsize::new(0)));
    let waker = Waker::from(counts.clone());
    (counts, waker)
}

fn wakes(counts: &Counts) -> usize {
    counts.0.load(Ordering::SeqCst)
}

fn poll<F: Future + ?Sized>(future: Pin<&mut F>, waker: &Waker) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(waker))
}

fn ready<T>(operation: crate::Operation<T>) -> Result<T> {
    let waker = futures::task::noop_waker();
    match pin!(operation.wait()).poll(&mut Context::from_waker(&waker)) {
        Poll::Ready(result) => result,
        Poll::Pending => panic!("operation still pending"),
    }
}

fn kernel() -> Kernel {
    Kernel::new(Limits::default()).expect("default limits")
}

fn running(kernel: &Kernel, name: &str) -> InstanceId {
    let changed = kernel.shared.changed.clone();
    let mut state = kernel.shared.state();
    let id = InstanceId {
        kernel: state.kernel,
        serial: state.next().expect("serial"),
    };
    // Queue fixtures model an instance without instantiating guest code.
    let artifact = ArtifactId {
        kernel: state.kernel,
        serial: 0,
    };
    state.instances.insert(
        id,
        Entry {
            name: name.into(),
            origin: InstanceOrigin::Wasm(artifact),
            manifest: Manifest {
                id: name.into(),
                version: Version::new(0, 1, 0),
                provides: BTreeMap::new(),
                dependencies: BTreeMap::new(),
            },
            slot: Arc::new(ExecutionSlot::new(changed, None)),
            bindings: BTreeMap::new(),
            phase: Phase::Running,
            batch: 0,
            reservation: None,
            in_flight: false,
            handles: 0,
            termination: None,
            last_error: None,
            queue: VecDeque::new(),
            worker: false,
        },
    );
    id
}

fn slot(kernel: &Kernel, id: InstanceId) -> Arc<ExecutionSlot> {
    kernel.shared.state().instances[&id].slot.clone()
}

fn enqueue(kernel: &Kernel, id: InstanceId) -> crate::Operation<Vec<u8>> {
    let (operation, completion) = Completion::pair(kernel.shared.changed.clone());
    let call = crate::observation::StageGuard::trace("call");
    let queue = call.scope(|| crate::observation::StageGuard::trace("call_queue_wait"));
    kernel
        .shared
        .state()
        .instances
        .get_mut(&id)
        .unwrap()
        .queue
        .push_back(Request {
            target: Target {
                instance: id,
                capability: "echo".into(),
            },
            method: "noop".into(),
            payload: Vec::new(),
            completion,
            deadline: Instant::now() + Duration::from_secs(60),
            call,
            queue,
        });
    operation
}

fn assert_parked<F: Future + ?Sized>(future: &mut Pin<&mut F>, waker: &Waker, counts: &Counts) {
    assert!(poll(future.as_mut(), waker).is_pending());
    assert_eq!(wakes(counts), 0, "arming a wait must not self-wake");
    assert!(poll(future.as_mut(), waker).is_pending());
    assert_eq!(wakes(counts), 0, "a repeated poll must not self-wake");
}

#[test]
fn parked_root_does_not_self_wake_until_the_real_slot_release() {
    let kernel = kernel();
    let id = running(&kernel, "root");
    let guest = slot(&kernel, id);
    let held = guest.try_lock().expect("slot starts idle");
    let operation = enqueue(&kernel, id);
    let (root_counts, root_waker) = counter();
    let (drain_counts, drain_waker) = counter();
    let busy = slot(&kernel, id);
    let mut root = pin!(kernel.shared.clone().run_queue(id));
    let mut drain = pin!(kernel.shared.wait_idle(std::slice::from_ref(&busy)));

    assert_parked(&mut root, &root_waker, &root_counts);
    assert_parked(&mut drain, &drain_waker, &drain_counts);

    drop(held);
    assert_eq!(wakes(&root_counts), 1, "one release wakes the parked root");
    assert_eq!(
        wakes(&drain_counts),
        1,
        "the same release wakes every listener"
    );
    assert!(poll(drain.as_mut(), &drain_waker).is_ready());
    assert_eq!(wakes(&drain_counts), 1, "observing idle must not self-wake");

    let _ = poll(root.as_mut(), &root_waker);
    assert_eq!(ready(operation), Err(Error::Revoked));
}

#[test]
fn wait_idle_does_not_self_wake_or_hold_an_idle_sibling() {
    let kernel = kernel();
    let idle_id = running(&kernel, "idle");
    let busy_id = running(&kernel, "busy");
    let idle = slot(&kernel, idle_id);
    let busy = slot(&kernel, busy_id);
    let held = busy.try_lock().expect("busy slot");
    let slots = [idle.clone(), busy.clone()];
    let (counts, waker) = counter();
    let mut waiting = pin!(kernel.shared.wait_idle(&slots));

    assert_parked(&mut waiting, &waker, &counts);
    assert!(idle.is_idle(), "drain must not hold the idle sibling");
    assert!(!busy.is_idle());

    let probe = idle.try_lock().expect("idle sibling stays lockable");
    assert_eq!(wakes(&counts), 0, "holding a probe guard is not a wake");
    drop(probe);
    assert_eq!(wakes(&counts), 1, "this wake belongs to the probe release");
    assert!(poll(waiting.as_mut(), &waker).is_pending());
    let parked = wakes(&counts);
    assert!(poll(waiting.as_mut(), &waker).is_pending());
    assert_eq!(
        parked,
        wakes(&counts),
        "re-parking after the probe must not self-wake"
    );

    drop(held);
    assert_eq!(wakes(&counts), parked + 1);
    assert!(poll(waiting.as_mut(), &waker).is_ready());
    assert_eq!(
        wakes(&counts),
        parked + 1,
        "becoming idle must not self-wake"
    );
}

#[test]
fn reservation_drop_wakes_a_root_that_holds_no_slot() {
    let kernel = kernel();
    let id = running(&kernel, "root");
    let operation = enqueue(&kernel, id);
    let reservation = Reservation::new(&kernel.shared, id).expect("reservation");
    let guest = slot(&kernel, id);
    assert!(guest.is_idle());
    let (counts, waker) = counter();
    let mut root = pin!(kernel.shared.clone().run_queue(id));

    assert_parked(&mut root, &waker, &counts);
    assert!(
        guest.is_idle(),
        "a reserved root must not hold its slot while parked"
    );
    assert!(kernel.shared.state().instances[&id].reservation.is_some());

    drop(reservation);
    assert_eq!(
        wakes(&counts),
        1,
        "ending a reservation broadcasts without a slot release"
    );
    assert!(kernel.shared.state().instances[&id].reservation.is_none());
    assert!(guest.is_idle());

    let _ = poll(root.as_mut(), &waker);
    assert_eq!(ready(operation), Err(Error::Revoked));
}

#[test]
fn cancel_finishes_a_parked_root_without_releasing_the_slot() {
    let kernel = kernel();
    let id = running(&kernel, "root");
    let guest = slot(&kernel, id);
    let held = guest.try_lock().expect("slot starts idle");
    let operation = enqueue(&kernel, id);
    let (counts, waker) = counter();
    let mut root = pin!(kernel.shared.clone().run_queue(id));

    assert_parked(&mut root, &waker, &counts);
    assert_eq!(operation.cancel(), CancelResult::QueuedCancelled);
    assert_eq!(wakes(&counts), 1, "the first queued cancel must broadcast");
    assert_eq!(operation.cancel(), CancelResult::QueuedCancelled);
    assert_eq!(wakes(&counts), 1, "a repeated cancel must not broadcast");
    assert!(!guest.is_idle(), "cancel must not require the slot");

    assert!(poll(root.as_mut(), &waker).is_ready());
    assert_eq!(wakes(&counts), 1, "observing cancel must not self-wake");
    assert!(!guest.is_idle());
    assert_eq!(ready(operation), Err(Error::Cancelled));
    drop(held);
}

#[test]
fn predicate_check_recovers_a_broadcast_that_had_no_listener() {
    let kernel = kernel();
    let id = running(&kernel, "root");
    let guest = slot(&kernel, id);
    let held = guest.try_lock().expect("slot starts idle");
    let cancelled = enqueue(&kernel, id);
    assert_eq!(cancelled.cancel(), CancelResult::QueuedCancelled);
    let (counts, waker) = counter();
    let mut root = pin!(kernel.shared.clone().run_queue(id));
    assert!(poll(root.as_mut(), &waker).is_ready());
    assert_eq!(
        wakes(&counts),
        0,
        "the check observes cancel without a parked listener"
    );
    assert_eq!(ready(cancelled), Err(Error::Cancelled));
    assert!(!guest.is_idle());
    drop(held);

    let idle = running(&kernel, "idle");
    let queued = enqueue(&kernel, idle);
    let (_counts, waker) = counter();
    let mut root = pin!(kernel.shared.clone().run_queue(idle));
    if poll(root.as_mut(), &waker).is_pending() {
        assert!(poll(root.as_mut(), &waker).is_ready());
    }
    assert_eq!(ready(queued), Err(Error::Revoked));
}

fn command_manifest() -> Manifest {
    let mut commands = BTreeMap::new();
    commands.insert(
        "run".into(),
        CommandDecl {
            dependencies: vec!["db".into()],
        },
    );
    let mut provides = BTreeMap::new();
    provides.insert(
        "cap".into(),
        ProvidedCapability {
            version: Version::new(1, 0, 0),
            commands,
        },
    );
    let mut dependencies = BTreeMap::new();
    dependencies.insert(
        "db".into(),
        Dependency {
            id: "store".into(),
            version: Version::new(1, 0, 0),
            optional: false,
        },
    );
    dependencies.insert(
        "log".into(),
        Dependency {
            id: "logger".into(),
            version: Version::new(1, 0, 0),
            optional: true,
        },
    );
    dependencies.insert(
        "unset".into(),
        Dependency {
            id: "store".into(),
            version: Version::new(1, 0, 0),
            optional: true,
        },
    );
    Manifest {
        id: "consumer".into(),
        version: Version::new(0, 1, 0),
        provides,
        dependencies,
    }
}

#[test]
fn resolve_uses_the_current_invocation_not_a_cached_binding_set() {
    let kernel = kernel();
    let id = running(&kernel, "consumer");
    let provider = running(&kernel, "provider");
    let db = Target {
        instance: provider,
        capability: "store".into(),
    };
    let log = Target {
        instance: provider,
        capability: "logger".into(),
    };
    {
        let mut state = kernel.shared.state();
        let entry = state.instances.get_mut(&id).unwrap();
        entry.manifest = command_manifest();
        entry.bindings.insert("db".into(), Some(db.clone()));
        entry.bindings.insert("log".into(), Some(log.clone()));
        entry.bindings.insert("unset".into(), None);
    }

    for scope in [InvocationScope::Init, InvocationScope::Stop] {
        assert_eq!(
            kernel.shared.resolve(id, &scope, "db").unwrap(),
            Some(db.clone())
        );
        assert_eq!(
            kernel.shared.resolve(id, &scope, "log").unwrap(),
            Some(log.clone())
        );
        assert_eq!(kernel.shared.resolve(id, &scope, "unset").unwrap(), None);
        assert!(matches!(
            kernel.shared.resolve(id, &scope, "ghost"),
            Err(Error::NotBound(alias)) if alias == "ghost"
        ));
    }

    let call = InvocationScope::Call {
        capability: "cap".into(),
        method: "run".into(),
    };
    assert_eq!(kernel.shared.resolve(id, &call, "db").unwrap(), Some(db));
    assert!(matches!(
        kernel.shared.resolve(id, &call, "log"),
        Err(Error::NotBound(alias)) if alias == "log"
    ));
    assert!(matches!(
        kernel.shared.resolve(id, &call, "unset"),
        Err(Error::NotBound(alias)) if alias == "unset"
    ));
    assert!(matches!(
        kernel.shared.resolve(
            id,
            &InvocationScope::Call {
                capability: "cap".into(),
                method: "missing".into(),
            },
            "db",
        ),
        Err(Error::UnknownCommand { capability, method })
            if capability == "cap" && method == "missing"
    ));
    assert!(matches!(
        kernel.shared.resolve(
            id,
            &InvocationScope::Call {
                capability: "absent".into(),
                method: "run".into(),
            },
            "db",
        ),
        Err(Error::NotBound(_))
    ));
}

#[test]
fn submit_rejects_an_unknown_command_without_enqueueing() {
    let mut kernel = kernel();
    let id = running(&kernel, "root");
    kernel
        .shared
        .state()
        .instances
        .get_mut(&id)
        .unwrap()
        .manifest = command_manifest();
    assert!(matches!(
        kernel.capability(id, "absent"),
        Err(Error::NotBound(_))
    ));
    let handle = kernel.capability(id, "cap").expect("provided capability");

    kernel.shared.state().instances.get_mut(&id).unwrap().phase = Phase::Stopping;
    assert_eq!(
        kernel.submit(&handle, "missing", Vec::new()).unwrap_err(),
        Error::Revoked
    );
    assert!(kernel.shared.state().instances[&id].queue.is_empty());

    kernel.shared.state().instances.get_mut(&id).unwrap().phase = Phase::Running;
    assert!(matches!(
        kernel.submit(&handle, "missing", Vec::new()),
        Err(Error::UnknownCommand { capability, method })
            if capability == "cap" && method == "missing"
    ));
    let entry = &kernel.shared.state().instances[&id];
    assert!(entry.queue.is_empty());
    assert!(!entry.worker);
}

#[test]
fn diagnostic_callbacks_observe_unlocked_state_during_queue_cleanup() {
    use std::sync::Weak;
    use tracing_subscriber::{Layer, layer::Context as LayerContext, prelude::*};

    struct Probe {
        shared: Weak<super::state::Shared>,
        blocked: Arc<AtomicUsize>,
        callbacks: Arc<AtomicUsize>,
    }

    impl Probe {
        fn check(&self) {
            self.callbacks.fetch_add(1, Ordering::Relaxed);
            if let Some(shared) = self.shared.upgrade()
                && shared.state.try_lock().is_err()
            {
                self.blocked.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    impl<S: tracing::Subscriber> Layer<S> for Probe {
        fn on_new_span(
            &self, _: &tracing::span::Attributes<'_>, _: &tracing::span::Id, _: LayerContext<'_, S>,
        ) {
            self.check();
        }

        fn on_record(
            &self, _: &tracing::span::Id, _: &tracing::span::Record<'_>, _: LayerContext<'_, S>,
        ) {
            self.check();
        }

        fn on_event(&self, _: &tracing::Event<'_>, _: LayerContext<'_, S>) {
            self.check();
        }

        fn on_enter(&self, _: &tracing::span::Id, _: LayerContext<'_, S>) {
            self.check();
        }

        fn on_exit(&self, _: &tracing::span::Id, _: LayerContext<'_, S>) {
            self.check();
        }

        fn on_close(&self, _: tracing::span::Id, _: LayerContext<'_, S>) {
            self.check();
        }
    }

    fn callable(kernel: &Kernel, name: &str) -> InstanceId {
        let id = running(kernel, name);
        kernel
            .shared
            .state()
            .instances
            .get_mut(&id)
            .unwrap()
            .manifest
            .provides
            .insert(
                "echo".into(),
                ProvidedCapability {
                    version: Version::new(1, 0, 0),
                    commands: [("noop".into(), CommandDecl::default())].into(),
                },
            );
        id
    }

    let mut kernel = Kernel::new(Limits {
        max_history: 0,
        ..Limits::default()
    })
    .unwrap();
    let blocked = Arc::new(AtomicUsize::new(0));
    let callbacks = Arc::new(AtomicUsize::new(0));
    let dispatch = tracing::Dispatch::new(tracing_subscriber::registry().with(Probe {
        shared: Arc::downgrade(&kernel.shared),
        blocked: blocked.clone(),
        callbacks: callbacks.clone(),
    }));
    tracing::dispatcher::with_default(&dispatch, || {
        let id = callable(&kernel, "pruned");
        let handle = kernel.capability(id, "echo").unwrap();
        let cancelled = kernel.submit(&handle, "noop", Vec::new()).unwrap();
        assert_eq!(cancelled.cancel(), CancelResult::QueuedCancelled);
        let revoked = kernel.submit(&handle, "noop", Vec::new()).unwrap();
        assert_eq!(ready(cancelled), Err(Error::Cancelled));
        kernel.shared.end(id, None);
        assert_eq!(ready(revoked), Err(Error::Revoked));
        assert!(
            kernel.instances().is_empty(),
            "history eviction must still take effect"
        );
        futures::executor::block_on(kernel.drive());

        let id = callable(&kernel, "worker-prune");
        let handle = kernel.capability(id, "echo").unwrap();
        let cancelled = kernel.submit(&handle, "noop", Vec::new()).unwrap();
        assert_eq!(cancelled.cancel(), CancelResult::QueuedCancelled);
        futures::executor::block_on(kernel.drive());
        assert_eq!(ready(cancelled), Err(Error::Cancelled));

        let id = callable(&kernel, "worker-result");
        let handle = kernel.capability(id, "echo").unwrap();
        let revoked = kernel.submit(&handle, "noop", Vec::new()).unwrap();
        futures::executor::block_on(kernel.drive());
        assert_eq!(ready(revoked), Err(Error::Revoked));
    });
    assert!(callbacks.load(Ordering::Relaxed) > 0);
    assert_eq!(
        blocked.load(Ordering::Relaxed),
        0,
        "subscriber ran under the state mutex"
    );
}
