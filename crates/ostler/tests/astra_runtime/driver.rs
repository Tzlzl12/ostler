use super::*;

// Joint 1/2/17, SD-T59/61, EA-T28/32, CA-T10, RA-T01/12/13/40/41,
// IA-T01/03/12/34, XA-T02/03, LI-T01/56.
#[test]
fn shared_prelink_has_distinct_stores_and_one_permit_until_last_stop() {
    let engine = engine_with_one_slot();
    let component = engine.compile(&PROVIDER).unwrap();
    let (a, da) = engine.runtime(config()).unwrap();
    let (b, db) = engine.runtime(config()).unwrap();
    assert_ne!(a.id(), b.id());
    let (ra, rb, observed) = drive(async {
        join!(da.run(), db.run(), async {
            let (left, right) = join!(a.start(&component), b.start(&component));
            let left = left.unwrap();
            let right = right.unwrap();
            let sibling = b.start(&component).await.unwrap();
            drop(component);
            full(&engine);
            assert_ne!(left.id(), right.id());
            assert_ne!(right.id(), sibling.id());
            assert!(a.instance(right.id()).await.is_err());
            write(&left, 17).await;
            write(&right, 31).await;
            assert_eq!(read(&sibling).await, b"0");
            assert_eq!(read(&left).await, b"17");
            let other =
                CapabilityId::new(&ContractLimits::default(), "store", "1.0.0+two").unwrap();
            assert_eq!(
                right
                    .call(&other, "read-key", br#"["current"]"#.to_vec())
                    .await
                    .unwrap(),
                b"200"
            );
            let id = right.id();
            drop(right);
            let recovered = b.instance(id).await.unwrap();
            let clone = a.clone();
            let report = a.shutdown().await.unwrap();
            assert!(matches!(
                clone.shutdown().await,
                Err(ShutdownError::AlreadyClosed)
            ));
            assert_eq!(report.terminated.len(), 1);
            assert_eq!(report.terminated[0].id, left.id());
            assert!(matches!(
                report.terminated[0].reason,
                TerminationReason::Shutdown
            ));
            assert!(left.stop().await.is_err());
            full(&engine);
            assert_eq!(read(&recovered).await, b"31");
            sibling.stop().await.unwrap();
            full(&engine);
            let stopped = recovered.stop().await.unwrap();
            assert_eq!(stopped.terminated.len(), 1);
            let member = &stopped.terminated[0];
            assert_eq!(member.id, id);
            assert!(matches!(member.reason, TerminationReason::Requested));
            assert!(matches!(member.cleanup, CleanupOutcome::Completed));
            assert!(b.instance(id).await.is_err());
            let replacement = engine.compile(&PROVIDER).unwrap();
            let new = b.start(&replacement).await.unwrap();
            assert_ne!(new.id(), id);
            assert!(matches!(
                recovered.call(&store(), "write", b"[77]".to_vec()).await,
                Err(CallError::NotStarted(_))
            ));
            assert_eq!(read(&new).await, b"0");
            b.shutdown().await.unwrap();
            report
        })
    });
    assert!(Arc::ptr_eq(&ra.unwrap(), &observed));
    assert!(observed.is_clean() && rb.unwrap().is_clean());
}

// Joint 3, RA-T04/05/08/09/10/16/35/40, IA-T13.
#[test]
fn only_last_control_drop_wakes_idle_driver_even_with_builder_and_instance() {
    let engine = engine_with_one_slot();
    let component = engine.compile(&PROVIDER).unwrap();
    let (runtime, driver) = engine.runtime(config()).unwrap();
    let mut driver = pin!(driver.run());
    let clone = runtime.clone();
    drop(runtime);
    drop(clone.shutdown());
    let builder = clone.instantiate(&component);
    let instance = while_open(driver.as_mut(), clone.start(&component)).unwrap();
    drop(component);
    drop(instance.stop());
    while_open(driver.as_mut(), write(&instance, 11));
    let signal = Arc::new(Signal::default());
    let waker = Waker::from(signal.clone());
    assert!(
        driver
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending()
    );
    assert!(!signal.0.load(Ordering::SeqCst));
    drop(clone);
    assert!(signal.0.load(Ordering::SeqCst));
    let report = drive(driver).unwrap();
    assert!(report.is_clean());
    assert_eq!(report.terminated.len(), 1);
    assert_eq!(report.terminated[0].id, instance.id());
    full(&engine); // The builder intentionally retains its input.
    drop(builder);
    engine.compile(&PROVIDER).unwrap();
    assert!(drive(instance.stop()).is_err());
}

// Joint 2/3, EA-T29/31, RA-T05/42/43/44, EO-T02.
#[test]
fn forced_exit_releases_mailbox_and_backend_without_waiting_for_ports() {
    let engine = engine_with_one_slot();
    let (a, da) = engine.runtime(config()).unwrap();
    let component = engine.compile(&PROVIDER).unwrap();
    let mut queued = Box::pin(a.instantiate(&component).start());
    drop(component);
    assert!(queued.as_mut().now_or_never().is_none());
    full(&engine);
    drop(da);
    let component = engine.compile(&PROVIDER).unwrap();
    assert!(matches!(drive(queued), Err(StartError::OutcomeUnknown(_))));
    assert!(drive(a.shutdown()).is_err());

    let (b, db) = engine.runtime(config()).unwrap();
    let mut driver = Box::pin(db.run());
    let instance = while_open(driver.as_mut(), b.start(&component)).unwrap();
    drop(component);
    full(&engine);
    let id = store();
    let mut request = pin!(instance.call(&id, "write", b"[1]".to_vec()));
    assert!(request.as_mut().now_or_never().is_none());
    drop(driver);
    engine.compile(&PROVIDER).unwrap();
    assert!(matches!(drive(request), Err(CallError::OutcomeUnknown(_))));
    assert!(drive(instance.stop()).is_err());
    assert!(drive(b.shutdown()).is_err());
}

// RA-T35/36/37/40. Register before the Driver can observe the close signal.
#[test]
fn cancelled_shutdown_keeps_signal_and_frees_observer_slot() {
    let engine = Engine::new().unwrap();
    let (runtime, driver) = engine.runtime(config()).unwrap();
    let mut slots: Vec<_> = (0..16).map(|_| Box::pin(runtime.shutdown())).collect();
    for slot in &mut slots {
        assert!(slot.as_mut().now_or_never().is_none());
    }
    assert!(matches!(
        drive(runtime.shutdown()),
        Err(ShutdownError::ObserverLimit)
    ));
    slots.pop();
    let mut next = Box::pin(runtime.shutdown());
    assert!(next.as_mut().now_or_never().is_none());
    let report = drive(driver.run()).unwrap();
    for slot in slots.into_iter().chain([next]) {
        assert!(Arc::ptr_eq(&report, &drive(slot).unwrap()));
    }
    assert!(matches!(
        drive(runtime.shutdown()),
        Err(ShutdownError::AlreadyClosed)
    ));

    let (runtime, driver) = engine.runtime(config()).unwrap();
    assert!(runtime.shutdown().now_or_never().is_none());
    assert!(drive(driver.run()).unwrap().is_clean());
    assert!(matches!(
        drive(runtime.shutdown()),
        Err(ShutdownError::AlreadyClosed)
    ));
}
