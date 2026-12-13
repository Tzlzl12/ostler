use super::*;
use ostler_build::{BuildOptions, componentize};

type Calls = Arc<Mutex<Vec<(Caller, String, Instant)>>>;

#[derive(Default)]
struct Store {
    value: u32,
    calls: Calls,
}

impl HostProvider for Store {
    fn call<'a>(
        &'a mut self, req: ProviderRequest<'a>,
    ) -> ProviderFuture<'a, ProviderResult<Vec<u8>>> {
        Box::pin(async move {
            assert_eq!(req.capability, &store());
            self.calls
                .lock()
                .unwrap()
                .push((req.caller, req.method.into(), req.deadline));
            match req.method {
                "read-key" => {}
                "write" => {
                    let [n]: [u32; 1] = serde_json::from_slice(req.payload).unwrap();
                    self.value = n;
                    if n == 66 {
                        panic!("native failure")
                    }
                }
                _ => panic!("unknown method"),
            }
            Ok(self.value.to_string().into_bytes())
        })
    }
}

// Joint 5/7/9. HA-T02/07/18/19/20/26/38/45/46/54/56
#[test]
fn sdk_authority_and_direct_caller_survive_rollback_and_nested_forwarding() {
    build::build_guests();
    assert!(
        build::cargo("build")
            .current_dir(build::fixture().join("../astra_runtime"))
            .status()
            .unwrap()
            .success()
    );
    let engine = Engine::new().unwrap();
    let compile = |name| {
        engine
            .compile(&componentize(&build::guest(name), &BuildOptions::default()).unwrap())
            .unwrap()
    };
    let consumer = compile("consumer");
    let forward = compile("rollback");
    let (rt, mut pump) = setup(&engine, |l| {
        l.calls.max_pending_roots_per_instance = 0;
        l.admission.max_external_calls = 1;
        l.admission.max_external_requests = 2;
    });
    let p = Store::default();
    let calls = p.calls.clone();
    let native = pump.run(rt.provide(spec(p))).unwrap();
    let (foreign, other) = setup(&engine, |_| {});
    assert!(matches!(
        foreign.instantiate(&forward).bind("target", &native),
        Err(Rejection::WrongRuntime)
    ));
    other.finish(&foreign);
    let bound = |i: &Instance| rt.instantiate(&forward).bind("target", i).unwrap().start();
    for (version, methods) in [
        (VERSION, &["read-key"][..]),
        ("1.0.0+two", &["read-key", "write"][..]),
    ] {
        let bad = pump
            .run(rt.provide(ProviderSpec::new(
                descriptor(version, methods, vec![]),
                Store::default(),
            )))
            .unwrap();
        assert!(matches!(
            pump.run(bound(&bad)),
            Err(StartError::NotStarted(_))
        ));
        pump.run(bad.stop()).unwrap();
    }
    let Err(StartError::RolledBack {
        cause: StartCause::Init(id, GuestError::Application(_)),
        members,
    }) = pump.run(bound(&native))
    else {
        panic!("expected partial Init failure")
    };
    assert!(matches!(
        &members[0].cleanup,
        CleanupOutcome::Failed(CleanupFailure::Returned(GuestError::Application(bytes)))
            if bytes == b"rollback failed"
    ));
    assert_eq!(
        calls
            .lock()
            .unwrap()
            .iter()
            .map(|(caller, m, _)| (*caller, m.as_str()))
            .collect::<Vec<_>>(),
        ["read-key", "write", "read-key", "write"].map(|m| (Caller::Instance(id), m))
    );
    let mid = pump.run(bound(&native)).unwrap();
    let top = pump.run(bound(&mid)).unwrap();
    let client = pump
        .run(
            rt.instantiate(&consumer)
                .bind("ro", &native)
                .unwrap()
                .bind("rw", &native)
                .unwrap()
                .start(),
        )
        .unwrap();
    assert!(matches!(client.info().source(), InstanceSource::Wasm(_)));
    assert_eq!(pump.run(rt.snapshot()).unwrap().instances.len(), 4);
    calls.lock().unwrap().clear();
    let probe = CapabilityId::new(&ContractLimits::default(), "probe", "1.0.0-rc.1+guest").unwrap();
    assert_eq!(
        pump.run(client.call(&probe, "exercise", b"[23]".to_vec()))
            .unwrap(),
        b"23"
    );
    let deadline = pump.time.now() + Duration::from_secs(2);
    let cap = store();
    let mut root = Box::pin(top.call_with(
        &cap,
        "write",
        b"[81]".to_vec(),
        CallOptions {
            timeout: Duration::from_secs(2),
        },
    ));
    assert!(root.as_mut().now_or_never().is_none());
    pump.time.advance(1);
    pump.idle();
    assert_eq!(root.now_or_never().unwrap().unwrap(), b"81");
    assert_eq!(
        pump.run(native.call(&cap, "read-key", b"pretend-instance".to_vec()))
            .unwrap(),
        b"81"
    );
    {
        let seen = calls.lock().unwrap();
        assert_eq!(seen.len(), 4);
        assert_eq!(seen[0].0, Caller::Instance(client.id()));
        assert_eq!(seen[1].0, Caller::Instance(client.id()));
        assert_eq!(
            seen[2],
            (Caller::Instance(mid.id()), "write".into(), deadline)
        );
        assert_eq!(seen[3].0, Caller::Host);
    }
    assert!(matches!(
        pump.run(native.stop()),
        Err(StopError::NotStarted(Rejection::HasConsumers))
    ));
    let report = pump
        .run(rt.stop_many(&[native.id(), mid.id(), client.id(), top.id()]))
        .unwrap();
    assert_eq!(report.terminated.last().unwrap().id, native.id());
    let broken = pump
        .run(rt.provide(spec(Store {
            value: 1,
            ..Default::default()
        })))
        .unwrap();
    let dependent = pump.run(bound(&broken)).unwrap();
    assert!(matches!(
        pump.run(call(&dependent, b"[66]")),
        Err(CallError::Returned(ReturnedError::GuestReported(
            GuestError::Application(_)
        )))
    ));
    assert!(pump.run(rt.instance(broken.id())).is_err());
    let replacement = pump.run(rt.provide(spec(Store::default()))).unwrap();
    assert!(pump.run(call(&dependent, b"[77]")).is_err());
    assert_eq!(
        pump.run(replacement.call(&cap, "read-key", vec![]))
            .unwrap(),
        b"0"
    );
    assert_eq!(
        pump.run(dependent.call(&cap, "read-key", br#"["local"]"#.to_vec()))
            .unwrap(),
        b"100"
    );
    assert!(pump.finish(&rt).is_clean());
}
