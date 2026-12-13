use super::*;

#[derive(PartialEq, Debug, Clone, Copy)]
enum Phase {
    Construct,
    First,
    Later,
    FutureDrop,
    ObjectDrop,
}

struct Probe {
    target: Instance,
    log: Log,
    fail: Option<Phase>,
    on_stop: bool,
    action: Option<Box<dyn FnOnce() + Send>>,
}
impl Probe {
    fn new(target: &Instance, log: &Log) -> Self {
        Self {
            target: target.clone(),
            log: log.clone(),
            fail: None,
            on_stop: false,
            action: None,
        }
    }
    fn visit(&self, phase: Phase) {
        let result = self.target.status().now_or_never();
        let name = match phase {
            Phase::Construct => "construct",
            Phase::First => "first",
            Phase::Later => "later",
            Phase::FutureDrop => "future drop",
            Phase::ObjectDrop => "object drop",
        };
        self.log.lock().unwrap().push(
            if matches!(
                result,
                Some(Err(QueryError::NotStarted(Rejection::ReentrantHostAccess)))
            ) {
                name
            } else {
                "unprotected"
            },
        );
        if self.fail == Some(phase) {
            match phase {
                Phase::First => std::panic::panic_any([3u32; 200]),
                Phase::Later => std::panic::panic_any("界".repeat(4000)),
                _ => panic!("deliberate {name}"),
            }
        }
    }
}
struct Check<'a, T>(&'a mut Probe, Option<T>, bool);
impl<T: Unpin> Future for Check<'_, T> {
    type Output = ProviderResult<T>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if !self.2 {
            self.2 = true;
            self.0.visit(Phase::First);
            if let Some(action) = self.0.action.take() {
                action()
            }
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        self.0.visit(Phase::Later);
        Poll::Ready(Ok(self.1.take().unwrap()))
    }
}
impl<T> Drop for Check<'_, T> {
    fn drop(&mut self) {
        self.0.visit(Phase::FutureDrop)
    }
}
impl HostProvider for Probe {
    fn call<'a>(
        &'a mut self, _: ProviderRequest<'a>,
    ) -> ProviderFuture<'a, ProviderResult<Vec<u8>>> {
        self.visit(Phase::Construct);
        Box::pin(Check(self, Some(vec![]), false))
    }
    fn stop(&mut self, _: StopContext) -> ProviderFuture<'_, ProviderResult<()>> {
        self.log.lock().unwrap().push("stop");
        if !self.on_stop {
            return Box::pin(async { Ok(()) });
        }
        self.visit(Phase::Construct);
        Box::pin(Check(self, Some(()), false))
    }
}
impl Drop for Probe {
    fn drop(&mut self) {
        self.visit(Phase::ObjectDrop)
    }
}

// HA-T28/32/33/37–41/43/47/48, joint 9
#[test]
fn each_borrowed_segment_is_guarded_and_independently_fallible() {
    use Phase::*;
    let (rt, mut pump) = domain();
    let other = pump.run(rt.provide(spec(Echo::new(&log())))).unwrap();
    for fail in [
        None,
        Some(Construct),
        Some(First),
        Some(Later),
        Some(FutureDrop),
        Some(ObjectDrop),
    ] {
        for on_stop in [false, true] {
            let events = log();
            let mut probe = Probe::new(&other, &events);
            probe.fail = fail;
            probe.on_stop = on_stop;
            let target = pump.run(rt.provide(spec(probe))).unwrap();
            let fault = fail.is_some() && fail != Some(ObjectDrop);
            if !on_stop {
                let outcome = pump.run(call(&target, b""));
                if fault {
                    let Err(CallError::ExecutionFault(summary)) = outcome else {
                        panic!("{outcome:?}")
                    };
                    assert_eq!(summary.id, target.id());
                    assert_eq!(summary.fault.kind, FaultKind::NativePanic);
                    assert!(summary.fault.message.len() <= 1024);
                } else {
                    outcome.unwrap();
                }
            }
            if on_stop || !fault {
                let report = pump.run(target.stop()).unwrap();
                let member = &report.terminated[0];
                assert!(matches!(member.reason, TerminationReason::Requested));
                if fault {
                    assert!(matches!(
                        &member.cleanup,
                        CleanupOutcome::Failed(CleanupFailure::Fault(f))
                            if f.fault.kind == FaultKind::NativePanic && f.kind == ExecutionKind::Stop && f.id == target.id() && f.entry == EntryStatus::Entered
                    ));
                } else {
                    assert!(matches!(member.cleanup, CleanupOutcome::Completed))
                }
                assert_eq!(
                    member.disposal_failure.as_ref().map(|f| f.kind),
                    (fail == Some(ObjectDrop)).then_some(FaultKind::NativePanic)
                );
            }
            let mut expected = vec![];
            if on_stop {
                expected.push("stop")
            }
            expected.push("construct");
            if fail != Some(Construct) {
                expected.push("first");
                if fail != Some(First) {
                    expected.push("later")
                }
                expected.push("future drop");
            }
            if !on_stop && !fault {
                expected.push("stop")
            }
            expected.push("object drop");
            assert_eq!(*events.lock().unwrap(), expected);
            assert!(pump.run(rt.instance(target.id())).is_err());
            assert_eq!(pump.run(call(&other, b"ok")).unwrap(), b"ok");
        }
    }
    assert!(pump.finish(&rt).is_clean());
}

// HA-T13/15/42. A channel's own Drop must not leak an unwind.
#[test]
fn abandoned_native_objects_keep_the_domain_guard_through_disposal() {
    for stage in 0..3 {
        let (rt, mut pump) = setup(&Engine::new().unwrap(), |l| l.instances.max_instances = 1);
        let other = pump.run(rt.provide(spec(Echo::new(&log())))).unwrap();
        let events = log();
        let mut probe = Probe::new(&other, &events);
        probe.fail = Some(Phase::ObjectDrop);
        let mut request = Box::pin(rt.provide(spec(probe)));
        assert!(request.as_mut().now_or_never().is_none());
        match stage {
            0 => {
                drop(request);
                pump.idle();
            }
            1 => {
                pump.idle();
                assert!(events.lock().unwrap().is_empty());
                drop(request);
            }
            _ => {
                drop(pump);
                drop(request);
            }
        }
        assert_eq!(*events.lock().unwrap(), ["object drop"]);
    }
}

// HA-T28–31/34, EO-T13–16. The host injects one poll into a synchronous
// callback. No future waits on its own driver inside the callback.
#[test]
fn reentry_preserves_ready_replies_and_rejects_fresh_submissions() {
    let (rt, mut pump) = setup(&Engine::new().unwrap(), |l| l.instances.max_instances = 2);
    let (foreign, mut other_pump) = domain();
    let other = pump.run(rt.provide(spec(Echo::new(&log())))).unwrap();
    let mut completed = Box::pin({
        let i = other.clone();
        async move { call(&i, b"known").await }
    });
    assert!(completed.as_mut().now_or_never().is_none());
    let events = log();
    let full = pump.run(rt.provide(spec(Echo::new(&log())))).unwrap();
    let input = spec(Echo::new(&events));
    let mut rejected = Box::pin({
        let r = rt.clone();
        async move { r.provide(input).await }
    });
    assert!(rejected.as_mut().now_or_never().is_none());
    pump.idle();
    pump.run(full.stop()).unwrap();
    let probe_log = log();
    let mut probe = Probe::new(&other, &probe_log);
    let r = rt.clone();
    let i = other.clone();
    let f = foreign.clone();
    probe.action = Some(Box::new(move || {
        assert_eq!(completed.now_or_never().unwrap().unwrap(), b"known");
        assert!(matches!(
            rejected.now_or_never(),
            Some(Err(ProvideError::Rejected {
                reason: Rejection::InstanceLimit(LimitViolation {
                    resource: LimitResource::Instances,
                    limit: 2,
                    observed: ObservedAmount::Exact(3)
                }),
                ..
            }))
        ));
        assert!(matches!(
            r.provide(spec(Echo::new(&log()))).now_or_never(),
            Some(Err(ProvideError::Rejected {
                reason: Rejection::ReentrantHostAccess,
                ..
            }))
        ));
        assert!(matches!(
            r.shutdown().now_or_never(),
            Some(Err(ShutdownError::ReentrantHostAccess))
        ));
        assert!(matches!(
            call(&i, b"bad").now_or_never(),
            Some(Err(CallError::NotStarted(Rejection::ReentrantHostAccess)))
        ));
        assert!(matches!(
            i.stop().now_or_never(),
            Some(Err(StopError::NotStarted(Rejection::ReentrantHostAccess)))
        ));
        assert!(f.snapshot().now_or_never().is_none());
    }));
    let target = pump.run(rt.provide(spec(probe))).unwrap();
    pump.run(call(&target, b"")).unwrap();
    assert_eq!(*events.lock().unwrap(), ["drop"]);
    assert_eq!(pump.run(other.status()).unwrap(), InstanceStatus::Running);
    other_pump.idle();
    assert!(other_pump.finish(&foreign).is_clean());
    assert!(pump.finish(&rt).is_clean());
}

// HA-T29/31/52. Already transferred work and shutdown outlive both observers.
#[test]
fn reentry_abandons_pending_observers_without_revoking_work_or_shutdown() {
    let (rt, mut pump) = domain();
    let events = log();
    let (device, release) = work::device(&events);
    let target = pump.run(rt.provide(spec(device))).unwrap();
    let mut pending = Box::pin({
        let i = target.clone();
        async move { call(&i, b"active").await }
    });
    assert!(pending.as_mut().now_or_never().is_none());
    pump.idle();
    let mut probe = Probe::new(&target, &log());
    probe.action = Some(Box::new(move || {
        assert!(matches!(
            pending.now_or_never(),
            Some(Err(CallError::OutcomeUnknown(
                AccessFailure::ReentrantHostAccess
            )))
        ));
    }));
    let observer = pump.run(rt.provide(spec(probe))).unwrap();
    pump.run(call(&observer, b"")).unwrap();
    let slot = Arc::new(Mutex::new(None));
    let result = log();
    let mut closer = Probe::new(&target, &result);
    closer.on_stop = true;
    let take = slot.clone();
    closer.action = Some(Box::new(move || {
        let shutdown: BoxFuture<'static, _> = take.lock().unwrap().take().unwrap();
        assert!(matches!(
            shutdown.now_or_never(),
            Some(Err(ShutdownError::OutcomeUnknown(
                AccessFailure::ReentrantHostAccess
            )))
        ));
    }));
    let check = pump.run(rt.provide(spec(closer))).unwrap();
    let mut shutdown = Box::pin({
        let r = rt.clone();
        async move { r.shutdown().await }
    });
    assert!(shutdown.as_mut().now_or_never().is_none());
    *slot.lock().unwrap() = Some(shutdown);
    pump.time.advance(6);
    pump.idle();
    assert_eq!(*events.lock().unwrap(), ["enter"]);
    assert!(matches!(
        rt.provide(spec(Echo::new(&log()))).now_or_never(),
        Some(Err(ProvideError::Rejected {
            reason: Rejection::Closing,
            ..
        }))
    ));
    release();
    let report = pump.settle().unwrap().unwrap();
    assert!(report.is_clean());
    assert!(report.terminated.iter().any(|m| m.id == check.id()));
    assert!(slot.lock().unwrap().is_none());
    assert_eq!(
        *events.lock().unwrap(),
        ["enter", "exit", "future", "stop", "object", "resource"]
    );
}

struct Payload(Log);
impl Drop for Payload {
    fn drop(&mut self) {
        self.0.lock().unwrap().push("payload");
        panic!("panic payload could not be disposed");
    }
}

struct Faulty(Log, bool);
impl Drop for Faulty {
    fn drop(&mut self) {
        self.0.lock().unwrap().push("provider");
        if self.1 {
            std::panic::panic_any(Payload(self.0.clone()));
        }
        panic!("provider failed");
    }
}
struct FaultyFuture<'a>(&'a mut Faulty);
impl Future for FaultyFuture<'_> {
    type Output = ProviderResult<Vec<u8>>;
    fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Self::Output> {
        self.0.0.lock().unwrap().push("poll");
        panic!("poll failed");
    }
}
impl Drop for FaultyFuture<'_> {
    fn drop(&mut self) {
        self.0.0.lock().unwrap().push("future");
        panic!("future failed");
    }
}
impl HostProvider for Faulty {
    fn call<'a>(
        &'a mut self, _: ProviderRequest<'a>,
    ) -> ProviderFuture<'a, ProviderResult<Vec<u8>>> {
        Box::pin(FaultyFuture(self))
    }
}

// HA-T38/39/41. Three independently caught unwinds have distinct owners.
#[test]
fn poll_fault_preserves_both_secondary_disposal_failures() {
    let (rt, mut pump) = domain();
    let events = log();
    let target = pump
        .run(rt.provide(spec(Faulty(events.clone(), false))))
        .unwrap();
    let Err(CallError::ExecutionFault(summary)) = pump.run(call(&target, b"")) else {
        panic!("expected a native fault")
    };
    assert_eq!(summary.id, target.id());
    assert_eq!(summary.fault.kind, FaultKind::NativePanic);
    assert_eq!(&*summary.fault.message, "poll failed");
    assert_eq!(
        summary.fault.future_drop_failure.as_deref(),
        Some("future failed")
    );
    let disposal = summary.disposal_failure.unwrap();
    assert_eq!(disposal.kind, FaultKind::NativePanic);
    assert_eq!(&*disposal.message, "provider failed");
    assert_eq!(*events.lock().unwrap(), ["poll", "future", "provider"]);
    assert!(pump.finish(&rt).terminated.is_empty());
}

// HA-T42/43. Even a rejection delivered to an unread receiver is still
// domain-owned. A fatal destructor failure must wake an otherwise idle driver.
#[test]
fn unclaimed_rejection_with_panicking_payload_terminates_driver() {
    let (rt, mut pump) = setup(&Engine::new().unwrap(), |l| l.instances.max_instances = 0);
    let events = log();
    let mut offer = Box::pin(rt.provide(spec(Faulty(events.clone(), true))));
    assert!(offer.as_mut().now_or_never().is_none());
    pump.idle();
    assert!(events.lock().unwrap().is_empty());
    drop(offer);
    assert_eq!(*events.lock().unwrap(), ["provider", "payload"]);
    assert!(pump.signal.0.load(Ordering::SeqCst));
    assert!(pump.settle().unwrap().is_err());
}

// HA-T42/43. A second unwind is fatal before its payload runs user Drop code.
#[test]
fn unclaimed_rejection_is_fatal_before_second_payload_drop_finishes() {
    use std::sync::mpsc::{Sender, channel};

    const TIMEOUT: Duration = Duration::from_secs(10);
    type Entered = Sender<Sender<()>>;
    struct Rejected(Entered);
    struct First(Entered);
    struct Second(Entered);

    impl HostProvider for Rejected {
        fn call<'a>(
            &'a mut self, _: ProviderRequest<'a>,
        ) -> ProviderFuture<'a, ProviderResult<Vec<u8>>> {
            unreachable!()
        }
    }
    impl Drop for Rejected {
        fn drop(&mut self) {
            std::panic::panic_any(First(self.0.clone()));
        }
    }
    impl Drop for First {
        fn drop(&mut self) {
            std::panic::panic_any(Second(self.0.clone()));
        }
    }
    impl Drop for Second {
        fn drop(&mut self) {
            let (release, wait) = channel();
            if self.0.send(release).is_ok() {
                let _ = wait.recv_timeout(TIMEOUT);
            }
        }
    }

    let (rt, mut pump) = setup(&Engine::new().unwrap(), |l| l.instances.max_instances = 0);
    let (entered, ready) = channel();
    let mut offer = Box::pin(rt.provide(spec(Rejected(entered))));
    assert!(offer.as_mut().now_or_never().is_none());
    pump.idle();
    std::thread::scope(|scope| {
        let worker = scope.spawn(move || drop(offer));
        let release = ready.recv_timeout(TIMEOUT).expect("second payload Drop");
        let mut shutdown = Box::pin(rt.shutdown());
        let initial = shutdown.as_mut().now_or_never();
        let outcome = pump.settle();
        let observed = initial.or_else(|| shutdown.now_or_never());
        release.send(()).expect("payload Drop timed out");
        worker.join().unwrap();
        assert!(matches!(outcome, Some(Err(_))), "{outcome:?}");
        assert!(
            matches!(observed, Some(Err(ShutdownError::DriverGone))),
            "{observed:?}"
        );
    });
}

// HA-T26/41/47. No callable StopContext exists when the deadline overflows.
#[test]
fn overflowing_stop_deadline_still_disposes_native_and_records_failure() {
    let (rt, mut pump) = setup(&Engine::new().unwrap(), |l| {
        l.lifecycle.stop_timeout = Duration::MAX
    });
    assert!(pump.time.now().checked_add(Duration::MAX).is_none());
    let events = log();
    let target = pump.run(rt.provide(spec(Echo::new(&events)))).unwrap();
    let report = pump.run(target.stop()).unwrap();
    assert_eq!(*events.lock().unwrap(), ["drop"]);
    assert!(matches!(
        report.terminated[0].cleanup,
        CleanupOutcome::Failed(CleanupFailure::InvalidDeadline)
    ));
    assert!(pump.run(rt.instance(target.id())).is_err());
    assert!(pump.finish(&rt).terminated.is_empty());
}

// HA-T42/43. The pending call is woken before the driver resumes. If the
// abandoned envelope is fatal, no further business poll may consume the wake.
#[test]
fn fatal_abandoned_envelope_preempts_other_ready_native_work() {
    let (rt, mut pump) = domain();
    let active = log();
    let (device, release) = work::device(&active);
    let target = pump.run(rt.provide(spec(device))).unwrap();
    let mut pending = Box::pin(call(&target, b"waiting"));
    assert!(pending.as_mut().now_or_never().is_none());
    pump.idle();
    assert_eq!(*active.lock().unwrap(), ["enter"]);
    let events = log();
    let mut offer = Box::pin(rt.provide(spec(Faulty(events.clone(), true))));
    assert!(offer.as_mut().now_or_never().is_none());
    drop(offer);
    assert!(events.lock().unwrap().is_empty());
    release();
    assert!(pump.settle().unwrap().is_err());
    assert_eq!(*events.lock().unwrap(), ["provider", "payload"]);
    let observed = active.lock().unwrap();
    assert!(!observed.contains(&"exit"), "{observed:?}");
    assert!(!observed.contains(&"stop"), "{observed:?}");
    for name in ["resource", "future", "object"] {
        assert_eq!(observed.iter().filter(|s| **s == name).count(), 1);
    }
}
