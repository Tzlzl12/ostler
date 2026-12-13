use super::*;

// Joint 2, EA-T31, CA-T12/27, EO-T06, IA-T13.
#[test]
fn guest_error_keeps_store_but_trap_releases_it_before_reply() {
    let engine = engine_with_one_slot();
    let component = engine.compile(&PROVIDER).unwrap();
    let engine = &engine;
    let result = drive(engine.run(config(), |runtime| async move {
        let instance = runtime.start(&component).await.unwrap();
        drop(component);
        write(&instance, 12).await;
        let error = instance
            .call(&store(), "read-key", br#"["error"]"#.to_vec())
            .await;
        assert!(
            matches!(error, Err(CallError::Returned(ReturnedError::GuestReported(
            GuestError::Application(bytes)
        ))) if bytes == br#""application""#)
        );
        full(engine);
        assert_eq!(read(&instance).await, b"12");
        let error = instance
            .call(&store(), "read-key", br#"["trap"]"#.to_vec())
            .await;
        let Err(CallError::ExecutionFault(summary)) = error else {
            panic!("{error:?}")
        };
        assert_eq!(summary.id, instance.id());
        assert!(matches!(summary.fault.kind, FaultKind::WasmTrap));
        let replacement = engine.compile(&PROVIDER).unwrap();
        assert!(runtime.instance(instance.id()).await.is_err());
        assert!(instance.stop().await.is_err());
        let fresh = runtime.start(&replacement).await.unwrap();
        assert_eq!(read(&fresh).await, b"0");
        Ok::<_, ()>(instance.id())
    }))
    .unwrap();
    assert!(result.shutdown.is_clean());
    assert_eq!(result.shutdown.terminated.len(), 1);
    assert_ne!(result.shutdown.terminated[0].id, result.value);
}

// EO-T01, XA-T01. Before handoff zero timeout must not need the Driver.
// A submitted command whose deadline elapses in the mailbox must not execute.
#[test]
fn elapsed_calls_cannot_write_even_if_the_driver_was_not_polled() {
    let engine = Engine::new().unwrap();
    let component = engine.compile(&PROVIDER).unwrap();
    let clock = ManualClock::new();
    let (runtime, driver) = engine.runtime(RuntimeConfig::new(clock.clone())).unwrap();
    let mut driver = pin!(driver.run());
    let instance = while_open(driver.as_mut(), runtime.start(&component)).unwrap();
    let id = store();
    let attempt =
        |timeout| instance.call_with(&id, "write", b"[66]".to_vec(), CallOptions { timeout });
    assert!(matches!(
        drive(attempt(Duration::ZERO)),
        Err(CallError::NotStarted(NotStartedReason::DeadlineExceeded))
    ));
    let timeout = Duration::from_millis(5);
    let mut queued = pin!(attempt(timeout));
    assert!(queued.as_mut().now_or_never().is_none());
    clock.advance(timeout);
    assert!(matches!(
        while_open(driver.as_mut(), queued),
        Err(CallError::NotStarted(NotStartedReason::DeadlineExceeded))
    ));
    assert_eq!(while_open(driver.as_mut(), read(&instance)), b"0");
    drop(runtime);
    assert!(drive(driver).unwrap().is_clean());
}

// Joint 5/10, XA-T23, CA-T28, EO-T06. A real child trap cannot
// turn the parent's safe SDK error into a fault, or rebind to a new leaf.
#[test]
fn nested_calls_survive_child_fault_and_denied_memory_growth() {
    let engine = Engine::new().unwrap();
    let provider = engine.compile(&PROVIDER).unwrap();
    let forwarder = engine.compile(&ROLLBACK).unwrap();
    let consumer = engine.compile(&CONSUMER).unwrap();
    let mut cfg = config();
    cfg.limits.admission.max_external_calls = 1;
    cfg.limits.calls.max_pending_roots_per_instance = 0;
    let result = drive(engine.run(cfg, |runtime| async move {
        let leaf = runtime.start(&provider).await.unwrap();
        write(&leaf, 1).await;
        let middle = runtime
            .instantiate(&forwarder)
            .bind("target", &leaf)
            .unwrap()
            .start()
            .await
            .unwrap();
        let root = runtime
            .instantiate(&consumer)
            .bind("ro", &middle)
            .unwrap()
            .bind("rw", &middle)
            .unwrap()
            .start()
            .await
            .unwrap();
        exercise(&root, 55).await;
        assert_eq!(read(&leaf).await, b"55");

        let id = store();
        let call = |key: &str| middle.call(&id, "read-key", format!(r#"["{key}"]"#).into_bytes());
        assert!(
            matches!(call("trap").await, Err(CallError::Returned(ReturnedError::GuestReported(
            GuestError::Application(bytes)
        ))) if bytes == br#""target failed""#)
        );
        assert!(runtime.instance(leaf.id()).await.is_err());
        let replacement = runtime.start(&provider).await.unwrap();
        assert!(matches!(call("current").await, Err(CallError::Returned(_))));
        assert_eq!(call("local").await.unwrap(), b"100");
        // CA-T37, LI-T41. Even the growth alone would exceed 8 MiB.
        assert_eq!(call("grow").await.unwrap(), b"4294967295");
        assert_eq!(call("local").await.unwrap(), b"100");
        assert_eq!(read(&replacement).await, b"0");
        assert_eq!(root.status().await.unwrap(), InstanceStatus::Running);
        Ok::<_, ()>(())
    }))
    .unwrap();
    assert!(result.shutdown.is_clean());
    assert_eq!(result.shutdown.terminated.len(), 3);
}

// Joint 7, RA-T17/19/20, LI-T12/19/21/47, XA-T46. Keep the only call
// permit in the mailbox while exercising a real timer and a management slot.
#[test]
fn single_waiter_slot_is_reclaimed_on_drop_and_deadline_without_driver_traffic() {
    let engine = Engine::new().unwrap();
    let component = engine.compile(&PROVIDER).unwrap();
    let clock = ManualClock::new();
    let mut cfg = RuntimeConfig::new(clock.clone());
    cfg.limits.admission.max_external_calls = 1;
    cfg.limits.admission.max_external_requests = 2;
    cfg.limits.admission.max_admission_waiters = 1;
    let (runtime, driver) = engine.runtime(cfg).unwrap();
    let mut driver = pin!(driver.run());
    let instance = while_open(driver.as_mut(), runtime.start(&component)).unwrap();
    let id = store();
    let mut first = pin!(instance.call(&id, "write", b"[12]".to_vec()));
    assert!(first.as_mut().now_or_never().is_none());
    let timeout = Duration::from_millis(10);
    let attempt = || instance.call_with(&id, "write", b"[42]".to_vec(), CallOptions { timeout });
    let mut cancelled = Box::pin(attempt());
    assert!(cancelled.as_mut().now_or_never().is_none());
    assert!(matches!(
        drive(attempt()),
        Err(CallError::NotStarted(Rejection::AdmissionWaitFull(
            LimitViolation {
                resource: LimitResource::AdmissionWaiters,
                limit: 1,
                observed: ObservedAmount::Exact(2)
            }
        )))
    ));
    drop(cancelled);

    let mut waiting = pin!(attempt());
    let signal = Arc::new(Signal::default());
    let waker = Waker::from(signal.clone());
    assert!(
        waiting
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending()
    );
    let mut query = pin!(runtime.instance(instance.id()));
    assert!(query.as_mut().now_or_never().is_none());
    clock.advance(timeout);
    assert!(signal.0.load(Ordering::SeqCst));
    assert!(matches!(
        drive(waiting),
        Err(CallError::NotStarted(Rejection::DeadlineExceeded))
    ));
    assert!(attempt().now_or_never().is_none());
    let recovered = while_open(driver.as_mut(), query).unwrap();
    assert_eq!(while_open(driver.as_mut(), first).unwrap(), b"12");
    assert_eq!(while_open(driver.as_mut(), read(&recovered)), b"12");
    assert!(while_open(driver.as_mut(), runtime.snapshot()).is_ok());
    let (shutdown, exit) = drive(async { join!(runtime.shutdown(), driver) });
    assert!(Arc::ptr_eq(&shutdown.unwrap(), &exit.unwrap()));
}

// Joint 2/7/10, CA-T12/34, RA-T42, LA-T57, LI-T31/32, XA-T17, EO-T06/08.
// The leaf write proves entry before we inject the deadline or drop the Driver.
#[test]
fn active_guest_holds_its_permit_through_yields_until_fuel_fault_or_forced_exit() {
    let engine = Engine::with_config(EngineConfig {
        compilation: CompilationLimits {
            max_compiled_components: 2,
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    let provider = engine.compile(&PROVIDER).unwrap();
    for force_exit in [false, true] {
        let clock = ManualClock::new();
        let mut cfg = RuntimeConfig::new(clock.clone());
        cfg.limits.calls.max_pending_roots_per_instance = 0;
        let (runtime, driver) = engine.runtime(cfg).unwrap();
        let mut driver = Box::pin(driver.run());
        let forwarder = engine.compile(&ROLLBACK).unwrap();
        let (leaf, middle) = while_open(driver.as_mut(), async {
            let leaf = runtime.start(&provider).await.unwrap();
            write(&leaf, 1).await;
            let middle = runtime
                .instantiate(&forwarder)
                .bind("target", &leaf)
                .unwrap()
                .start()
                .await
                .unwrap();
            (leaf, middle)
        });
        drop(forwarder);
        let id = store();
        let mut spin = pin!(middle.call(&id, "read-key", br#"["spin"]"#.to_vec()));
        assert!(spin.as_mut().now_or_never().is_none());
        while_open(driver.as_mut(), async {
            // XA-T17 permits QueueFull while the internal write owns the leaf.
            loop {
                match leaf.call(&id, "read-key", br#"["current"]"#.to_vec()).await {
                    Ok(value) if value == b"77" => break,
                    Ok(value) => assert_eq!(value, b"1"),
                    Err(CallError::NotStarted(Rejection::QueueFull(LimitViolation {
                        resource: LimitResource::PendingRoots,
                        limit: 0,
                        observed: ObservedAmount::Exact(1),
                    }))) => continue,
                    other => panic!("unexpected leaf probe result: {other:?}"),
                }
            }
        });
        full(&engine);
        assert!(matches!(
            while_open(
                driver.as_mut(),
                middle.call(&id, "read-key", br#"["local"]"#.to_vec())
            ),
            Err(CallError::NotStarted(Rejection::QueueFull(
                LimitViolation {
                    resource: LimitResource::PendingRoots,
                    limit: 0,
                    observed: ObservedAmount::Exact(1)
                }
            )))
        ));
        clock.advance(Duration::from_secs(5));
        full(&engine);
        if force_exit {
            drop(driver);
            assert!(matches!(drive(spin), Err(CallError::OutcomeUnknown(_))));
            assert!(drive(runtime.shutdown()).is_err());
        } else {
            let Err(CallError::ExecutionFault(fault)) = while_open(driver.as_mut(), spin) else {
                panic!("the real Fuel fault must take precedence over the soft deadline");
            };
            assert_eq!(fault.id, middle.id());
            assert!(matches!(fault.fault.kind, FaultKind::FuelExhausted));
            assert!(while_open(driver.as_mut(), runtime.instance(middle.id())).is_err());
            assert_eq!(while_open(driver.as_mut(), read(&leaf)), b"77");
            drop(runtime);
            let report = drive(driver).unwrap();
            assert_eq!(report.terminated.len(), 1);
            assert_eq!(report.terminated[0].id, leaf.id());
        }
        engine.compile(&PROVIDER).unwrap();
    }
}
