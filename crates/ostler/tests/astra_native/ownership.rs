use super::*;

// HA-T01–04/08/09/16/35/47/51/55
#[test]
fn unobserved_publication_survives_without_compilation_or_control_leases() {
    let engine = Engine::with_config(EngineConfig {
        compilation: CompilationLimits {
            max_compiled_components: 0,
            max_compiled_source_bytes: 0,
            max_concurrent_compilations: 0,
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    let (rt, mut pump) = setup(&engine, |_| {});
    let service = log();
    let label = Label::new("duplicate").unwrap();
    let make = || spec(Echo::new(&service)).label(label.clone());
    let mut first = Box::pin(rt.provide(make()));
    let second = pump.run(rt.provide(make())).unwrap();
    assert_eq!(pump.run(rt.snapshot()).unwrap().instances.len(), 1);
    assert!(first.as_mut().now_or_never().is_none());
    pump.idle();
    drop(first);
    let snapshot = pump.run(rt.snapshot()).unwrap();
    assert_eq!(snapshot.instances.len(), 2);
    let item = snapshot
        .instances
        .iter()
        .find(|x| x.info.id() != second.id())
        .unwrap();
    assert!(
        matches!(item.info.source(), InstanceSource::Native(d) if d.contract()==second.contract())
    );
    assert_eq!(item.status, InstanceStatus::Running);
    assert_eq!(item.info.label(), Some(&label));
    assert!(service.lock().unwrap().is_empty());
    let recovered = pump.run(rt.instance(item.info.id())).unwrap();
    assert_eq!(pump.run(call(&recovered, b"test")).unwrap(), b"test");
    pump.run(second.stop()).unwrap();
    assert_eq!(*service.lock().unwrap(), ["call", "stop", "drop"]);
    drop(rt);
    let report = pump.settle().unwrap().unwrap();
    assert_eq!(report.terminated[0].id, recovered.id());
    assert_eq!(
        *service.lock().unwrap(),
        ["call", "stop", "drop", "stop", "drop"]
    );
    assert_eq!(Arc::strong_count(&service), 1);
}

fn invalid(service: &Log, requirement: Requirement, methods: Vec<String>) -> ProviderSpec {
    let import = ImportDecl {
        alias: "x".into(),
        name: "store".into(),
        version: VERSION.into(),
        requirement,
        methods,
    };
    ProviderSpec::new(
        descriptor(VERSION, &["write"], vec![import]),
        Echo::new(service),
    )
}

// HA-T05/11/12/13/14/15/17, EO-T17–19
#[test]
fn handoff_distinguishes_rejection_abandonment_and_lost_outcomes() {
    let (rt, mut pump) = setup(&Engine::new().unwrap(), |l| l.instances.max_instances = 1);
    for requirement in [Requirement::Required, Requirement::Optional] {
        for methods in [vec![], vec!["write".into()]] {
            let events = log();
            let provided = invalid(&events, requirement, methods);
            let (d, _, object) = provided.into_parts();
            let ptr = std::ptr::from_ref(&*object).cast::<()>();
            let label = Label::new("same").unwrap();
            let input = ProviderSpec::boxed(d.clone(), object).label(label.clone());
            let Err(ProvideError::Rejected {
                reason: Rejection::InvalidDescriptor,
                spec: returned,
            }) = pump.run(rt.provide(input))
            else {
                panic!("expected real rejection")
            };
            let (desc, l, object) = returned.into_parts();
            assert_eq!(desc, d);
            assert_eq!(l, Some(label));
            assert_eq!(std::ptr::from_ref(&*object).cast::<()>(), ptr);
            assert!(events.lock().unwrap().is_empty());
            drop(object);
            assert_eq!(*events.lock().unwrap(), ["drop"]);
        }
    }
    assert!(pump.run(rt.snapshot()).unwrap().instances.is_empty());
    let events = log();
    let make = || rt.provide(spec(Echo::new(&events)));
    drop(make());
    let mut cancelled = Box::pin(make());
    assert!(cancelled.as_mut().now_or_never().is_none());
    drop(cancelled);
    assert_eq!(*events.lock().unwrap(), ["drop"]);
    pump.idle();
    assert_eq!(*events.lock().unwrap(), ["drop", "drop"]);
    assert!(pump.run(rt.snapshot()).unwrap().instances.is_empty());
    let active = pump.run(make()).unwrap();
    assert!(matches!(
        pump.run(make()),
        Err(ProvideError::Rejected {
            reason: Rejection::InstanceLimit(LimitViolation {
                resource: LimitResource::Instances,
                limit: 1,
                observed: ObservedAmount::Exact(2)
            }),
            ..
        })
    ));
    let mut lost = Box::pin(make());
    assert!(lost.as_mut().now_or_never().is_none());
    drop(pump);
    assert!(matches!(
        lost.now_or_never(),
        Some(Err(ProvideError::OutcomeUnknown {
            reason: AccessFailure::DriverGone
        }))
    ));
    assert!(matches!(
        make().now_or_never(),
        Some(Err(ProvideError::Rejected {
            reason: Rejection::DriverGone,
            ..
        }))
    ));
    assert_eq!(*events.lock().unwrap(), ["drop"; 6]);
    drop(active);
}

// HA-T06. Accepted declarations have 5+9+8+5 logical bytes.
#[test]
fn admission_rechecks_engine_contract_limits_without_encoding_native_descriptors() {
    for limits in [
        ContractLimits {
            max_exports: 0,
            ..Default::default()
        },
        ContractLimits {
            max_total_methods: 1,
            ..Default::default()
        },
        ContractLimits {
            max_methods_per_interface: 1,
            ..Default::default()
        },
        ContractLimits {
            max_identifier_bytes: 8,
            ..Default::default()
        },
        ContractLimits {
            max_contract_value_bytes: 26,
            ..Default::default()
        },
        ContractLimits {
            max_contract_bytes: 1,
            max_contract_value_bytes: 27,
            ..Default::default()
        },
    ] {
        let accepted = limits.max_contract_bytes == 1;
        let engine = Engine::with_config(EngineConfig {
            contract: limits,
            ..Default::default()
        })
        .unwrap();
        let (rt, mut pump) = setup(&engine, |_| {});
        let result = pump.run(rt.provide(spec(Echo::new(&log()))));
        if accepted {
            result.unwrap();
        } else {
            assert!(matches!(
                result,
                Err(ProvideError::Rejected {
                    reason: Rejection::InvalidDescriptor,
                    ..
                })
            ));
        }
        assert_eq!(pump.finish(&rt).terminated.len(), usize::from(accepted));
    }
}

// HA-T11/12/14. Distinguish admission waiters from handed-off commands.
#[test]
fn waiting_and_expired_provides_never_publish_or_consume_stop_rights() {
    let (rt, mut pump) = setup(&Engine::new().unwrap(), |l| {
        l.admission.max_external_requests = 1;
        l.admission.max_external_calls = 0;
        l.admission.max_admission_waiters = 1;
    });
    let service = log();
    let make = || rt.provide(spec(Echo::new(&service)));
    let mut handed = Box::pin(make());
    let mut waiter = Box::pin(make());
    assert!(handed.as_mut().now_or_never().is_none());
    assert!(waiter.as_mut().now_or_never().is_none());
    assert!(matches!(
        make().now_or_never(),
        Some(Err(ProvideError::Rejected {
            reason: Rejection::AdmissionWaitFull(LimitViolation {
                resource: LimitResource::AdmissionWaiters,
                limit: 1,
                observed: ObservedAmount::Exact(2)
            }),
            ..
        }))
    ));
    drop(waiter);
    assert_eq!(*service.lock().unwrap(), ["drop"; 2]);
    pump.time.advance(6);
    pump.idle();
    assert!(matches!(
        handed.now_or_never(),
        Some(Err(ProvideError::Rejected {
            reason: Rejection::DeadlineExceeded,
            ..
        }))
    ));
    assert!(pump.run(rt.snapshot()).unwrap().instances.is_empty());
    let accepted = pump.run(make()).unwrap();
    assert_eq!(pump.finish(&rt).terminated[0].id, accepted.id());
    assert_eq!(
        *service.lock().unwrap(),
        ["drop", "drop", "drop", "stop", "drop"]
    );
}
