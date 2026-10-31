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
    Entry, GuestSlot, InstanceId, Kernel, Limits, Phase, Request, Target, lifecycle::Reservation,
};
use crate::{CancelResult, Error, Manifest, Result, operation::Completion};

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
    state.instances.insert(
        id,
        Entry {
            name: name.into(),
            manifest: Manifest {
                id: name.into(),
                version: Version::new(0, 1, 0),
                provides: Vec::new(),
                requires: Vec::new(),
            },
            slot: Arc::new(GuestSlot::new(changed)),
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

fn slot(kernel: &Kernel, id: InstanceId) -> Arc<GuestSlot> {
    kernel.shared.state().instances[&id].slot.clone()
}

fn enqueue(kernel: &Kernel, id: InstanceId) -> crate::Operation<Vec<u8>> {
    let (operation, completion) = Completion::pair(kernel.shared.changed.clone());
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
