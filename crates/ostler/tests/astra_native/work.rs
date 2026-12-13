use super::*;
use futures::channel::oneshot;

struct Resource(Log);
impl Drop for Resource {
    fn drop(&mut self) {
        self.0.lock().unwrap().push("resource")
    }
}

struct Waiting(Log);
impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.lock().unwrap().push("future")
    }
}

pub(super) struct Device {
    events: Log,
    rx: Option<oneshot::Receiver<Resource>>,
    resource: Option<Resource>,
    pub(super) deadlines: Arc<Mutex<Vec<Instant>>>,
}
pub(super) fn device(events: &Log) -> (Device, impl FnOnce() + use<>) {
    let (tx, rx) = oneshot::channel();
    let resource = Resource(events.clone());
    (
        Device {
            events: events.clone(),
            rx: Some(rx),
            resource: None,
            deadlines: Arc::default(),
        },
        move || drop(tx.send(resource)),
    )
}
impl HostProvider for Device {
    fn call<'a>(
        &'a mut self, req: ProviderRequest<'a>,
    ) -> ProviderFuture<'a, ProviderResult<Vec<u8>>> {
        self.deadlines.lock().unwrap().push(req.deadline);
        self.events.lock().unwrap().push("enter");
        Box::pin(async move {
            let _waiting = Waiting(self.events.clone());
            if let Some(rx) = self.rx.take() {
                self.resource = Some(rx.await.unwrap());
            }
            assert!(self.resource.is_some());
            self.events.lock().unwrap().push("exit");
            Ok(req.payload.to_vec())
        })
    }
    fn stop(&mut self, cx: StopContext) -> ProviderFuture<'_, ProviderResult<()>> {
        self.deadlines.lock().unwrap().push(cx.deadline);
        self.events.lock().unwrap().push("stop");
        Box::pin(async { Ok(()) })
    }
}
impl Drop for Device {
    fn drop(&mut self) {
        self.events.lock().unwrap().push("object")
    }
}

// HA-T10/11/21/26/27/49/52. Timeout does not revoke a resource from its worker.
#[test]
fn cancellation_and_drain_wait_for_real_external_completion() {
    let (rt, mut pump) = setup(&Engine::new().unwrap(), |l| {
        l.admission.max_external_calls = 1;
        l.lifecycle.stop_timeout = Duration::from_secs(13);
    });
    let events = log();
    let (p, release) = device(&events);
    let deadlines = p.deadlines.clone();
    let target = pump.run(rt.provide(spec(p))).unwrap();
    let other = pump.run(rt.provide(spec(Echo::new(&log())))).unwrap();
    let mut active = Box::pin(call(&target, b"held"));
    let start = pump.time.now();
    assert!(active.as_mut().now_or_never().is_none());
    assert!(events.lock().unwrap().is_empty());
    pump.idle();
    assert_eq!(*events.lock().unwrap(), ["enter"]);
    drop(active);
    pump.time.advance(6);
    let mut waiting = Box::pin(call(&other, b"permit"));
    assert!(waiting.as_mut().now_or_never().is_none());
    let mut stop = Box::pin(target.stop());
    assert!(stop.as_mut().now_or_never().is_none());
    pump.idle();
    assert_eq!(pump.run(target.status()).unwrap(), InstanceStatus::Draining);
    let mut provide = Box::pin(rt.provide(spec(Echo::new(&log()))));
    assert!(provide.as_mut().now_or_never().is_none());
    pump.idle();
    assert!(waiting.as_mut().now_or_never().is_none());
    assert!(provide.as_mut().now_or_never().is_none());
    assert!(stop.as_mut().now_or_never().is_none());
    assert_eq!(*events.lock().unwrap(), ["enter"]);
    std::thread::spawn(release).join().unwrap();
    assert!(pump.signal.0.load(Ordering::SeqCst));
    pump.idle();
    let report = stop.now_or_never().unwrap().unwrap();
    assert!(matches!(
        report.terminated[0].cleanup,
        CleanupOutcome::Completed
    ));
    assert_eq!(
        *events.lock().unwrap(),
        ["enter", "exit", "future", "stop", "object", "resource"]
    );
    assert_eq!(
        *deadlines.lock().unwrap(),
        [
            start + Duration::from_secs(5),
            start + Duration::from_secs(19)
        ]
    );
    assert_eq!(pump.run(waiting).unwrap(), b"permit");
    provide.now_or_never().unwrap().unwrap();
    assert!(pump.finish(&rt).is_clean());
}

// HA-T17/42/53. The worker still owns a valid resource after Driver drop.
#[test]
fn forced_exit_drops_the_borrow_before_the_backend_without_stop() {
    let (rt, mut pump) = domain();
    let events = log();
    let (p, release) = device(&events);
    let i = pump.run(rt.provide(spec(p))).unwrap();
    let mut active = Box::pin(call(&i, b"held"));
    assert!(active.as_mut().now_or_never().is_none());
    pump.idle();
    drop(pump);
    assert_eq!(*events.lock().unwrap(), ["enter", "future", "object"]);
    assert!(matches!(
        active.now_or_never(),
        Some(Err(CallError::OutcomeUnknown(AccessFailure::DriverGone)))
    ));
    std::thread::spawn(release).join().unwrap();
    assert_eq!(
        *events.lock().unwrap(),
        ["enter", "future", "object", "resource"]
    );
}

struct Bytes(Time, usize);
impl HostProvider for Bytes {
    fn call<'a>(
        &'a mut self, req: ProviderRequest<'a>,
    ) -> ProviderFuture<'a, ProviderResult<Vec<u8>>> {
        Box::pin(async move {
            assert_eq!(req.caller, Caller::Host);
            self.1 += 1;
            let mut value = Vec::with_capacity(1 << 20);
            value.extend_from_slice(req.payload);
            match req.payload {
                b"late" => {
                    self.0.advance(6);
                    value.push(1);
                    Ok(value)
                }
                b"err!" => {
                    value.push(1);
                    Err(value)
                }
                b"trap" => Err(value),
                _ => Ok(value),
            }
        })
    }
    fn stop(&mut self, _: StopContext) -> ProviderFuture<'_, ProviderResult<()>> {
        let n = self.1;
        Box::pin(async move { Err(vec![0; n]) })
    }
}

// HA-T23–26/48, EO-T05
#[test]
fn safe_errors_and_oversize_returns_preserve_execution_facts() {
    let (rt, mut pump) = setup(&Engine::new().unwrap(), |l| l.calls.max_payload_bytes = 4);
    for n in [4, 5] {
        let i = pump
            .run(rt.provide(spec(Bytes(pump.time.clone(), 0))))
            .unwrap();
        assert!(matches!(
            pump.run(i.call(&store(), "bad", vec![])),
            Err(CallError::NotStarted(Rejection::UnknownMethod))
        ));
        assert!(matches!(
            pump.run(call(&i, b"12345")),
            Err(CallError::NotStarted(Rejection::PayloadTooLarge(
                LimitViolation {
                    resource: LimitResource::InputBytes,
                    limit: 4,
                    observed: ObservedAmount::Exact(5)
                }
            )))
        ));
        assert!(matches!(
            pump.run(call(&i, b"trap")),
            Err(CallError::Returned(ReturnedError::NativeApplication(data))) if &*data == b"trap"
        ));
        for bytes in [b"err!", b"late"] {
            let Err(CallError::AfterExecution(failure)) = pump.run(call(&i, bytes)) else {
                panic!("expected completion failure")
            };
            assert_eq!(failure.deadline_exceeded(), bytes == b"late");
            let limit = failure.output_limit().unwrap();
            assert_eq!(
                limit,
                LimitViolation {
                    resource: LimitResource::OutputBytes,
                    limit: 4,
                    observed: ObservedAmount::Exact(5)
                }
            );
        }
        for _ in 3..n {
            let result = pump.run(call(&i, b"pass")).unwrap();
            assert_eq!(result, b"pass");
            assert_eq!(result.capacity(), 4);
        }
        let report = pump.run(i.stop()).unwrap();
        let failure = &report.terminated[0].cleanup;
        if n == 4 {
            assert!(matches!(
                failure,
                CleanupOutcome::Failed(CleanupFailure::NativeApplication(data)) if data.len() == 4
            ));
        } else {
            assert!(matches!(
                failure,
                CleanupOutcome::Failed(CleanupFailure::AfterExecution(f))
                    if f.output_limit().unwrap() == (LimitViolation {resource: LimitResource::OutputBytes,limit:4, observed: ObservedAmount::Exact(5)})
            ));
        }
        assert!(pump.run(i.stop()).is_err());
    }
    assert!(pump.finish(&rt).is_clean());
}
