use super::*;

// EO-T32/33. The inferred type becomes ambiguous if Clone is ever added.
#[test]
fn observation_is_optional_and_producer_is_linear() {
    trait Check<T> {
        fn check() {}
    }
    impl<T> Check<()> for T {}
    impl<T: Clone> Check<u8> for T {}
    <ObservationProducer as Check<_>>::check();
    let (rt, mut pump) = setup(&Engine::new().unwrap(), |cfg| {
        assert!(cfg.observation.is_none())
    });
    assert_eq!(pump.run(rt.snapshot()).unwrap().event_watermark, None);
    pump.finish(&rt);
    let options = ObservationOptions::default();
    assert_eq!((options.capacity, options.max_event_bytes), (256, 2048));
    assert_eq!(options.level, ObservationLevel::Basic);
    for (capacity, max_event_bytes) in [(0, 2048), (1, MIN_EVENT_BYTES - 1), (usize::MAX, 2048)] {
        assert!(
            observation_channel(ObservationOptions {
                capacity,
                max_event_bytes,
                ..options
            })
            .is_err()
        );
    }
    assert!(
        observation_channel(ObservationOptions {
            max_event_bytes: MIN_EVENT_BYTES,
            ..options
        })
        .is_ok()
    );
}

// EO-T34/35/37/46/47/49/55. One slot can never hold the entire shutdown.
#[test]
fn watermark_counts_lost_events_and_shutdown_keeps_no_history() {
    let (rt, mut pump, mut rx) = observed(
        &Engine::new().unwrap(),
        ObservationOptions {
            capacity: 1,
            ..Default::default()
        },
        |l| l.instances.max_instances = 1,
    );
    assert_eq!(pump.run(rt.snapshot()).unwrap().event_watermark, Some(0));
    assert!(rx.recv().now_or_never().is_none());
    let mut previous = None;
    for _ in 0..300 {
        let instance = pump.run(rt.provide(spec(Leaf::default()))).unwrap();
        if let Some(old) = previous {
            assert_ne!(old, instance.id());
            assert!(pump.run(rt.instance(old)).is_err());
        }
        previous = Some(instance.id());
        pump.run(instance.stop()).unwrap();
        assert!(pump.run(instance.status()).is_err());
    }
    let snapshot = pump.run(rt.snapshot()).unwrap();
    assert!(snapshot.instances.is_empty());
    assert_eq!(snapshot.usage.instances, 0);
    assert_eq!(snapshot.event_watermark, Some(rx.stats().attempted));
    assert!(rx.stats().dropped_full >= 599);
    let first = rx.recv().now_or_never().unwrap().unwrap();
    assert_eq!(first.seq, 1);
    let watermark = snapshot.event_watermark.unwrap();
    assert!(pump.finish(&rt).terminated.is_empty());
    assert!(rt.snapshot().now_or_never().unwrap().is_err());
    let stats = rx.stats();
    assert_eq!(stats.end, ObservationEnd::Normal);
    assert_eq!(stats.attempted, watermark + 2);
    assert_eq!(stats.enqueued, 2);
    assert_eq!(stats.dropped_full, stats.attempted - 2);
    let closing = rx.recv().now_or_never().unwrap().unwrap();
    assert_eq!(closing.seq, watermark + 1);
    assert_eq!(closing.kind, EventKind::RuntimeClosing);
    assert!(rx.recv().now_or_never().unwrap().is_none());
    assert_eq!(rx.stats(), stats);
}

// EO-T36/38/45. A pending receive cannot keep Driver or provider alive.
#[test]
fn interruption_drains_the_published_prefix_and_receiver_drop_is_harmless() {
    for interrupt in [false, true] {
        let (rt, mut pump, mut rx) = observed(&Engine::new().unwrap(), Default::default(), |_| {});
        let mut recv = Box::pin(rx.recv());
        let wake = Arc::new(Signal::default());
        let waker = Waker::from(wake.clone());
        assert!(
            recv.as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
        let provider = Leaf::default();
        let dropped = provider.dropped.clone();
        let instance = pump.run(rt.provide(spec(provider))).unwrap();
        assert!(wake.0.load(Ordering::SeqCst));
        drop(recv);
        let retained = pump.run(rt.snapshot()).unwrap();
        if interrupt {
            drop(pump);
            let events = drain(rx, rt.id(), ObservationEnd::Interrupted);
            assert!(
                events
                    .iter()
                    .any(|e| e.kind == EventKind::InstancePublished { id: instance.id() })
            );
            assert!(!events.iter().any(|e| e.kind == EventKind::RuntimeClosed));
        } else {
            drop(rx);
            assert_eq!(
                pump.run(instance.call(&store(), "write", b"1".to_vec()))
                    .unwrap(),
                b"1"
            );
            assert!(pump.finish(&rt).is_clean());
        }
        assert!(dropped.load(Ordering::SeqCst));
        assert_eq!(retained.instances[0].info.id(), instance.id());
    }
}

// EO-T39. An abandoned rejected spec is still domain owned. A second
// destructor panic while disposing the first panic payload is driver-fatal.
#[test]
fn fatal_is_distinct_from_normal_and_interrupted_even_when_full() {
    struct Bad;
    struct Payload;
    impl Drop for Bad {
        fn drop(&mut self) {
            std::panic::panic_any(Payload)
        }
    }
    impl Drop for Payload {
        fn drop(&mut self) {
            panic!("private payload")
        }
    }
    impl HostProvider for Bad {
        fn call<'a>(
            &'a mut self, _: ProviderRequest<'a>,
        ) -> ProviderFuture<'a, ProviderResult<Vec<u8>>> {
            unreachable!()
        }
    }
    for capacity in [1, 32] {
        let (rt, mut pump, rx) = observed(
            &Engine::new().unwrap(),
            ObservationOptions {
                capacity,
                ..detailed()
            },
            |l| l.instances.max_instances = 0,
        );
        let mut offer = Box::pin(rt.provide(spec(Bad)));
        assert!(offer.as_mut().now_or_never().is_none());
        pump.idle();
        drop(offer);
        assert!(pump.settle().unwrap().is_err());
        let stats = rx.stats();
        let events = drain(rx, rt.id(), ObservationEnd::FatalKnown);
        assert!(
            events
                .iter()
                .any(|e| matches!(e.kind, EventKind::RequestRejected { .. }))
        );
        assert!(!events.iter().any(|e| e.kind == EventKind::RuntimeClosed));
        assert!(!format!("{events:?}").contains("private payload"));
        if capacity == 1 {
            assert!(stats.dropped_full > 0);
        } else {
            assert_eq!(events.last().unwrap().kind, EventKind::RuntimeFatal);
        }
    }
}

// EO-T05/50/51/56. Error bytes remain available to their actual caller.
#[test]
fn opaque_application_errors_are_not_logged_or_reclassified() {
    let (rt, mut pump, rx) = observed(&Engine::new().unwrap(), Default::default(), |_| {});
    let instance = pump.run(rt.provide(spec(Leaf::default()))).unwrap();
    let secret = b"provider-fault:private-business-data".repeat(1024);
    let error = pump
        .run(instance.call(&store(), "write", secret.clone()))
        .unwrap_err();
    assert!(
        matches!(&error, CallError::Returned(ReturnedError::NativeApplication(bytes)) if **bytes == secret)
    );
    assert!(std::error::Error::source(&error).is_none());
    assert!(pump.finish(&rt).is_clean());
    let events = drain(rx, rt.id(), ObservationEnd::Normal);
    for e in &events {
        assert!(matches!(
            e.kind,
            EventKind::RuntimeClosing
                | EventKind::RuntimeClosed
                | EventKind::InstancePublished { .. }
                | EventKind::PhaseChanged { .. }
                | EventKind::InstanceTerminated { .. }
        ));
    }
    for value in [
        format!("{error:?}"),
        format!("{error}"),
        format!("{events:?}"),
    ] {
        assert!(!value.contains("private-business-data"));
        assert!(!value.contains("112, 114, 111, 118, 105, 100, 101, 114"));
        assert!(value.len() < 2048);
    }
}

// EO-T42. Drop after dispatch, before a real Native poll panic.
#[test]
fn abandoned_call_still_produces_exactly_one_trusted_fault() {
    let (rt, mut pump, rx) = observed(&Engine::new().unwrap(), detailed(), |_| {});
    let (release, gate) = futures::channel::oneshot::channel();
    let provider = Leaf {
        gate: Some(gate),
        dropped: Arc::default(),
    };
    let dropped = provider.dropped.clone();
    let instance = pump.run(rt.provide(spec(provider))).unwrap();
    let cap = store();
    let mut root = Box::pin(instance.call(&cap, "write", b"panic".to_vec()));
    assert!(root.as_mut().now_or_never().is_none());
    pump.idle();
    let active = pump.run(rt.snapshot()).unwrap();
    let ExecutionSummary::Active {
        id,
        kind: ExecutionKind::Call,
    } = active.instances[0].execution
    else {
        panic!()
    };
    drop(root);
    release.send(()).unwrap();
    pump.idle();
    assert!(dropped.load(Ordering::SeqCst));
    assert!(pump.finish(&rt).terminated.is_empty());
    let events = drain(rx, rt.id(), ObservationEnd::Normal);
    let faults: Vec<_> = events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::FaultDetected { .. }))
        .collect();
    assert_eq!(faults.len(), 1);
    assert_eq!(
        faults[0].kind,
        EventKind::FaultDetected {
            id: instance.id(),
            execution: Some(id),
            kind: FaultKind::NativePanic
        }
    );
    assert!(faults[0].text.is_none());
    assert!(events.iter().any(|e| matches!(e.kind, EventKind::ExecutionFinished { execution, outcome: ExecutionOutcome::Fault, .. } if execution == id)));
}
