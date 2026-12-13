use super::*;

// Joint 1/4/13, EA-T35, CA-T05, IA-T21/22/26/27, LA-T04/07/08/36/37,
// XA-T05, SD-T60 (runtime authorization).
#[test]
fn existing_bindings_route_by_domain_and_preserve_method_authority() {
    let engine = Engine::new().unwrap();
    let provider = engine.compile(&PROVIDER).unwrap();
    let consumer = engine.compile(&CONSUMER).unwrap();
    let foreign = Engine::new().unwrap().compile(&PROVIDER).unwrap();
    let (a, da) = engine.runtime(config()).unwrap();
    let (b, db) = engine.runtime(config()).unwrap();
    let (ra, rb, ()) = drive(async {
        join!(da.run(), db.run(), async {
            assert!(matches!(
                a.start(&foreign).await,
                Err(StartError::NotStarted(_))
            ));
            assert!(matches!(
                a.start(&consumer).await,
                Err(StartError::NotStarted(_))
            ));
            let pa = a.start(&provider).await.unwrap();
            let pb = b.start(&provider).await.unwrap();
            if let Ok(mixed) = a
                .instantiate(&consumer)
                .bind("ro", &pa)
                .unwrap()
                .bind("rw", &pb)
            {
                assert!(matches!(
                    mixed.start().await,
                    Err(StartError::NotStarted(_))
                ));
            }
            let bind = |rt: &Runtime, p: &Instance| {
                rt.instantiate(&consumer)
                    .bind("ro", p)
                    .unwrap()
                    .bind("rw", p)
                    .unwrap()
            };
            let ca = bind(&a, &pa).start().await.unwrap();
            let cb = bind(&b, &pb).start().await.unwrap();
            assert!(matches!(
                pa.stop().await,
                Err(StopError::NotStarted(Rejection::HasConsumers))
            ));
            join!(exercise(&ca, 14), exercise(&cb, 28));
            assert_eq!(read(&pa).await, b"14");
            assert_eq!(read(&pb).await, b"28");
            ca.stop().await.unwrap();
            assert_eq!(read(&pa).await, b"14");
            pa.stop().await.unwrap();
            let next = a.start(&provider).await.unwrap();
            assert!(matches!(
                bind(&a, &pa).start().await,
                Err(StartError::NotStarted(_))
            ));
            assert_eq!(read(&next).await, b"0");
            a.shutdown().await.unwrap();
            exercise(&cb, 35).await;
            b.shutdown().await.unwrap();
        })
    });
    assert_eq!(ra.as_ref().unwrap().terminated.len(), 1);
    assert_eq!(rb.as_ref().unwrap().terminated.len(), 2);
    assert!(ra.unwrap().is_clean() && rb.unwrap().is_clean());
}

fn key(value: &str) -> BatchKey {
    BatchKey::new(value).unwrap()
}

// Joint 4/8, IA-T24/26/39/43, LA-T01/02/10/34/36.
#[test]
fn forward_edges_and_duplicate_labels_do_not_weaken_group_stop_closure() {
    let engine = Engine::new().unwrap();
    let provider = engine.compile(&PROVIDER).unwrap();
    let consumer = engine.compile(&CONSUMER).unwrap();
    let label = Label::new("shared").unwrap();
    let client = InstanceSpec::new(&consumer)
        .with_label(label.clone())
        .bind("ro", BindingTarget::New(key("store")))
        .unwrap()
        .bind("rw", BindingTarget::New(key("store")))
        .unwrap();
    let batch = ActivationBatch::new()
        .add(key("client"), client)
        .unwrap()
        .add(key("store"), InstanceSpec::new(&provider).with_label(label))
        .unwrap();
    let result = drive(engine.run(config(), |runtime| async move {
        let group = runtime.start_batch(batch).await.unwrap();
        let client = group.instance(&key("client")).unwrap();
        let store = group.instance(&key("store")).unwrap();
        assert_ne!(client.id(), store.id());
        assert_eq!(client.info().label(), store.info().label());
        assert_eq!(
            group.members().map(|(_, id)| id).collect::<Vec<_>>(),
            [client.id(), store.id()]
        );
        let external = runtime
            .instantiate(&consumer)
            .bind("ro", &store)
            .unwrap()
            .bind("rw", &store)
            .unwrap()
            .start()
            .await
            .unwrap();
        assert!(matches!(
            group.stop().await,
            Err(StopError::NotStarted(Rejection::HasConsumers))
        ));
        exercise(&client, 10).await;
        exercise(&external, 11).await;
        assert_eq!(read(&store).await, b"11");
        external.stop().await.unwrap();
        let report = group.stop().await.unwrap();
        assert_eq!(report.terminated.len(), 2);
        for id in [client.id(), store.id()] {
            assert!(
                report
                    .terminated
                    .iter()
                    .any(|m| m.id == id && matches!(m.cleanup, CleanupOutcome::Completed))
            );
            assert!(runtime.instance(id).await.is_err());
        }
        assert!(group.stop().await.is_err());
        Ok::<_, ()>(group)
    }))
    .unwrap();
    assert!(result.shutdown.terminated.is_empty());
    assert!(drive(result.value.stop()).is_err());
}

// Joint 4/8, IA-T24/29/31, LA-T11/30/33, EO-T22.
#[test]
fn cycle_is_rejected_before_init_and_real_init_failure_preserves_rollback_errors() {
    let engine = Engine::new().unwrap();
    let partial = engine.compile(&ROLLBACK).unwrap();
    let provider = engine.compile(&PROVIDER).unwrap();
    let result = drive(engine.run(config(), |runtime| async move {
        let node = |name| {
            InstanceSpec::new(&partial)
                .bind("target", BindingTarget::New(key(name)))
                .unwrap()
        };
        let cycle = ActivationBatch::new()
            .add(key("blocked"), node("a"))
            .unwrap()
            .add(key("a"), node("b"))
            .unwrap()
            .add(key("b"), node("a"))
            .unwrap();
        let Err(StartError::NotStarted(Rejection::Cycle(path))) = runtime.start_batch(cycle).await
        else {
            panic!("expected a cycle before Init")
        };
        // Either starting vertex is valid. The blocked consumer is not on the loop.
        assert_eq!(path.len(), 2);
        for (consumer, provider) in [("a", "b"), ("b", "a")] {
            assert!(path.contains(&CycleEdge {
                consumer: key(consumer),
                alias: "target".into(),
                provider: key(provider),
            }));
        }
        let single = ActivationBatch::new()
            .add(key("self"), node("self"))
            .unwrap();
        assert!(matches!(
            runtime.start_batch(single).await,
            Err(StartError::NotStarted(Rejection::Cycle(path)))
                if path.as_ref() == [CycleEdge {
                    consumer: key("self"),
                    alias: "target".into(),
                    provider: key("self"),
                }]
        ));
        assert!(runtime.snapshot().await.unwrap().instances.is_empty());

        let batch = ActivationBatch::new()
            .add(key("bad"), node("good"))
            .unwrap()
            .add(key("good"), InstanceSpec::new(&provider))
            .unwrap();
        let Err(StartError::RolledBack {
            cause: StartCause::Init(id, GuestError::Application(init)),
            members,
        }) = runtime.start_batch(batch).await
        else {
            panic!("expected Init rollback")
        };
        assert_eq!(init, b"init failed");
        assert_eq!(members.len(), 2);
        for member in &members {
            assert!(matches!(
                member.reason,
                TerminationReason::ActivationRollback
            ));
            assert!(runtime.instance(member.id).await.is_err());
            if member.id == id {
                assert_eq!(member.batch_key.as_ref(), Some(&key("bad")));
                assert!(matches!(&member.cleanup,
                    CleanupOutcome::Failed(CleanupFailure::Returned(GuestError::Application(bytes)))
                    if bytes == b"rollback failed"));
            } else {
                assert_eq!(member.batch_key.as_ref(), Some(&key("good")));
                assert!(matches!(member.cleanup, CleanupOutcome::Completed));
            }
        }
        assert!(members.iter().any(|m| m.id == id));
        assert_ne!(members[0].id, members[1].id);
        assert!(runtime.snapshot().await.unwrap().instances.is_empty());

        let existing = runtime.start(&provider).await.unwrap();
        let failure = runtime
            .instantiate(&partial)
            .bind("target", &existing)
            .unwrap()
            .start()
            .await;
        assert!(
            matches!(failure, Err(StartError::RolledBack { members, .. }) if members.len() == 1)
        );
        assert_eq!(read(&existing).await, b"42");
        existing.stop().await.unwrap();
        Ok::<_, ()>(())
    }))
    .unwrap();
    assert!(result.shutdown.is_clean());
    assert!(result.shutdown.terminated.is_empty());
}

// Joint 16, IA-T49/50, EO-T45/59. Never poll the first reply again. A
// snapshot only identifies a candidate because the host reserved that label.
#[test]
fn lost_reply_allows_current_identity_lookup_without_pinning_or_replay() {
    let engine = engine_with_one_slot();
    let provider = engine.compile(&PROVIDER).unwrap();
    let (runtime, driver) = engine.runtime(config()).unwrap();
    let mut driver = pin!(driver.run());
    let launch = |name| {
        runtime
            .instantiate(&provider)
            .label(Label::new(name).unwrap())
            .start()
    };
    let mut lost = Box::pin(launch("unique"));
    assert!(lost.as_mut().now_or_never().is_none());
    let other = while_open(driver.as_mut(), launch("other")).unwrap();
    let snapshot = while_open(driver.as_mut(), runtime.snapshot()).unwrap();
    drop(lost);
    assert_eq!(snapshot.id, runtime.id());
    assert_eq!(snapshot.instances.len(), 2);
    let candidates: Vec<_> = snapshot
        .instances
        .iter()
        .filter(|entry| {
            entry.status == InstanceStatus::Running
                && entry.info.label().map(Label::as_str) == Some("unique")
        })
        .collect();
    assert_eq!(candidates.len(), 1);
    let id = candidates[0].info.id();
    assert_ne!(id, other.id());
    let recovered = while_open(driver.as_mut(), runtime.instance(id)).unwrap();
    while_open(driver.as_mut(), write(&recovered, 4));
    assert_eq!(while_open(driver.as_mut(), read(&other)), b"0");
    while_open(driver.as_mut(), recovered.stop()).unwrap();
    assert!(while_open(driver.as_mut(), runtime.instance(id)).is_err());
    let (x, y) = while_open(driver.as_mut(), async {
        join!(launch("same"), launch("same"))
    });
    assert_ne!(x.unwrap().id(), y.unwrap().id());
    let current = while_open(driver.as_mut(), runtime.snapshot()).unwrap();
    assert_eq!(
        current
            .instances
            .iter()
            .filter(|entry| entry.info.label().map(Label::as_str) == Some("same"))
            .count(),
        2
    );
    drop(provider);
    drop(runtime);
    assert!(drive(driver).unwrap().is_clean());
    engine.compile(&PROVIDER).unwrap();
    assert_eq!(candidates[0].info.id(), id);
    assert_eq!(current.instances.len(), 3);
}
