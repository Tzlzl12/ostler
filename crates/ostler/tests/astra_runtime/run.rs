use super::*;

// Joint 3/15, RA-T45/46/48/49/53, EO-T58.
#[test]
fn final_poll_merges_shutdown_with_real_business_result_once() {
    let engine = Engine::new().unwrap();
    let invoked = Cell::new(false);
    let business = |_: Runtime| {
        invoked.set(true);
        std::future::ready(Ok::<_, ()>(()))
    };
    drop(engine.run(config(), business));
    let mut invalid = config();
    invalid.limits.driver_turn_events = 0;
    assert!(matches!(
        drive(engine.run(invalid, business)),
        Err(RunError::Create(_))
    ));
    assert!(!invoked.get());

    for result in [Ok("done"), Err("failure")] {
        let effect = Cell::new(0);
        let observed = Cell::new(None);
        let (effect, observed) = (&effect, &observed);
        let output = drive(engine.run(config(), |runtime| async move {
            let report = runtime.shutdown().await.unwrap();
            effect.set(effect.get() + 1);
            observed.set(Some(report));
            result
        }));
        let report = match (output, result) {
            (Ok(success), Ok(value)) => {
                assert_eq!(success.value, value);
                success.shutdown
            }
            (
                Err(RunError::Business {
                    error,
                    cleanup: Ok(report),
                }),
                Err(expected),
            ) => {
                assert_eq!(error, expected);
                report
            }
            (unexpected, _) => panic!("{unexpected:?}"),
        };
        assert!(Arc::ptr_eq(&report, &observed.take().unwrap()));
        assert_eq!(effect.get(), 1);
    }
}

// Joint 15, RA-T48/54, EO-T58. The external channel outlives the operation.
#[test]
fn final_pending_poll_self_wake_cannot_repeat_or_undo_effects() {
    struct OnDrop<'a>(&'a Cell<bool>);
    impl Drop for OnDrop<'_> {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }

    let engine = Engine::new().unwrap();
    let dropped = Cell::new(false);
    let guard = OnDrop(&dropped);
    let (tx, rx) = std::sync::mpsc::channel();
    let mut run = pin!(engine.run(config(), |runtime| async move {
        let _guard = guard;
        let observed = runtime.shutdown().await.unwrap();
        poll_fn(|cx| {
            tx.send(observed.clone()).unwrap();
            cx.waker().wake_by_ref();
            Poll::<Result<(), ()>>::Pending
        })
        .await
    }));
    let mut cx = Context::from_waker(Waker::noop());
    for _ in 0..64 {
        match run.as_mut().poll(&mut cx) {
            Poll::Pending => assert!(
                rx.try_recv().is_err(),
                "final effect escaped into another poll"
            ),
            Poll::Ready(Err(RunError::Interrupted { driver: Ok(report) })) => {
                assert!(dropped.get());
                assert!(Arc::ptr_eq(&rx.try_recv().unwrap(), &report));
                assert!(matches!(
                    rx.try_recv(),
                    Err(std::sync::mpsc::TryRecvError::Disconnected)
                ));
                return;
            }
            other => panic!("{other:?}"),
        }
    }
    panic!("run did not finish after shutdown");
}

// Joint 3/8, RA-T47, LA-T48, EO-T25.
#[test]
fn shutdown_continues_after_multiple_failed_stops_and_preserves_business_result() {
    let engine = Engine::new().unwrap();
    let component = engine.compile(&PROVIDER).unwrap();
    for result in [Ok(123), Err("business error")] {
        let component = &component;
        let output = drive(engine.run(config(), |runtime| async move {
            for n in [99, 8, 99] {
                let instance = runtime.start(component).await.unwrap();
                write(&instance, n).await;
            }
            result
        }));
        let report = match (output, result) {
            (
                Err(RunError::Cleanup {
                    value,
                    cleanup: RunCleanupFailure::Report(report),
                }),
                Ok(expected),
            ) => {
                assert_eq!(value, expected);
                report
            }
            (
                Err(RunError::Business {
                    error,
                    cleanup: Ok(report),
                }),
                Err(expected),
            ) => {
                assert_eq!(error, expected);
                report
            }
            (unexpected, _) => panic!("{unexpected:?}"),
        };
        assert!(!report.is_clean());
        assert_eq!(report.terminated.len(), 3);
        let mut failed = 0;
        for member in &report.terminated {
            assert!(matches!(member.reason, TerminationReason::Shutdown));
            match &member.cleanup {
                CleanupOutcome::Completed => {}
                CleanupOutcome::Failed(CleanupFailure::Returned(GuestError::Application(
                    bytes,
                ))) => {
                    failed += 1;
                    assert_eq!(bytes, b"stop failed");
                }
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(failed, 2);
    }
}

// RA-T51, LA-T57. Keep the port after dropping the entire outer run Future.
#[test]
fn dropping_run_forces_exit_with_a_live_instance() {
    let engine = engine_with_one_slot();
    let component = engine.compile(&PROVIDER).unwrap();
    let saved = Cell::new(None);
    let saved_ref = &saved;
    let mut run = Box::pin(engine.run(config(), |runtime| async move {
        let instance = runtime.start(&component).await.unwrap();
        drop(component);
        saved_ref.set(Some(instance));
        pending::<Result<(), ()>>().await
    }));
    let instance = drive(poll_fn(|cx| {
        assert!(run.as_mut().poll(cx).is_pending());
        saved.take().map_or(Poll::Pending, Poll::Ready)
    }));
    full(&engine);
    drop(run);
    engine.compile(&PROVIDER).unwrap();
    assert!(drive(instance.stop()).is_err());
}
