mod support;

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use ostler::{
    AssemblyError, AssemblyRequest, BehaviorPolicy, BindingTarget, Error, FaultKind, HostProvider,
    InstanceCandidate, Kernel, Limits, Phase, Termination,
};

struct KvHost {
    entries: BTreeMap<String, String>,
    calls: usize,
}

impl KvHost {
    fn new(pairs: &[(&str, &str)]) -> Self {
        Self {
            entries: pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            calls: 0,
        }
    }
}

impl HostProvider for KvHost {
    fn call(
        &mut self, capability: &str, method: &str, payload: &[u8],
    ) -> std::result::Result<Vec<u8>, Vec<u8>> {
        assert_eq!(capability, "echo");
        assert_eq!(method, "record");
        self.calls += 1;
        let key = std::str::from_utf8(payload).map_err(|_| b"non-utf8".to_vec())?;
        let value = self
            .entries
            .get(key)
            .ok_or_else(|| format!("missing:{key}").into_bytes())?;
        Ok(format!("kv:{}:{key}={value}", self.calls).into_bytes())
    }
}

struct TrackingHost<F, S> {
    on_call: F,
    on_stop: S,
    stopped: Arc<AtomicBool>,
    dropped: Arc<AtomicBool>,
}

impl<F, S> HostProvider for TrackingHost<F, S>
where
    F: FnMut(&str, &str, &[u8]) -> std::result::Result<Vec<u8>, Vec<u8>> + Send + 'static,
    S: FnMut() -> std::result::Result<(), Vec<u8>> + Send + 'static,
{
    fn call(
        &mut self, capability: &str, method: &str, payload: &[u8],
    ) -> std::result::Result<Vec<u8>, Vec<u8>> {
        (self.on_call)(capability, method, payload)
    }

    fn stop(&mut self) -> std::result::Result<(), Vec<u8>> {
        self.stopped.store(true, Ordering::SeqCst);
        (self.on_stop)()
    }
}

impl<F, S> Drop for TrackingHost<F, S> {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
    }
}

#[test]
fn wasm_consumer_dynamically_queries_host_provider_and_tracks_state() {
    let mut kernel = Kernel::new(Limits::default()).expect("kernel");
    let host_id = kernel
        .register_host(
            "host-kv",
            support::provider_manifest("host-kv"),
            KvHost::new(&[("alpha", "A"), ("beta", "B")]),
        )
        .expect("register host provider");
    let snapshot = kernel.snapshot(host_id).expect("host snapshot");
    assert_eq!(snapshot.phase, Phase::Running);
    assert!(!snapshot.in_flight);

    let consumer_artifact = kernel
        .install(
            support::consumer_manifest("consumer", false),
            &support::component(""),
        )
        .expect("install consumer");
    let ids = support::activate(
        &mut kernel,
        vec![
            support::spec("consumer", consumer_artifact)
                .bind("dep", BindingTarget::Existing(host_id)),
        ],
    )
    .expect("activate consumer");
    let consumer_id = ids[0];

    let first = support::call(&mut kernel, consumer_id, "run", b"alpha").expect("first lookup");
    assert_eq!(first, b"kv:1:alpha=A");
    let second = support::call(&mut kernel, consumer_id, "run", b"beta").expect("second lookup");
    assert_eq!(second, b"kv:2:beta=B");
    let missing = support::call(&mut kernel, consumer_id, "run", b"gamma")
        .expect_err("missing key returns application error");
    assert_eq!(missing, Error::Application(b"missing:gamma".to_vec()));

    let closure_id = kernel
        .register_host(
            "host-fn",
            support::provider_manifest("host-fn"),
            |cap: &str, method: &str, payload: &[u8]| {
                Ok(format!("fn:{cap}:{method}:{}", String::from_utf8_lossy(payload)).into_bytes())
            },
        )
        .expect("register closure host provider");
    let reply = support::call(&mut kernel, closure_id, "record", b"ping").expect("closure call");
    assert_eq!(reply, b"fn:echo:record:ping");

    support::stop(&mut kernel, consumer_id).expect("stop consumer");
    support::stop(&mut kernel, host_id).expect("stop host provider");
    support::stop(&mut kernel, closure_id).expect("stop closure provider");
}

#[test]
fn register_host_enforces_validation_quota_reuse_and_authorization() {
    let mut kernel = Kernel::new(Limits {
        max_instances: 2,
        ..Limits::default()
    })
    .expect("kernel");

    let dep_err = kernel
        .register_host(
            "host-with-dep",
            support::consumer_manifest("host-with-dep", false),
            |_cap: &str, _method: &str, payload: &[u8]| Ok(payload.to_vec()),
        )
        .expect_err("host providers cannot declare dependencies");
    assert!(
        matches!(dep_err, Error::InvalidManifest(_)),
        "expected InvalidManifest, got {dep_err:?}"
    );

    let name_err = kernel
        .register_host(
            "",
            support::provider_manifest("host-empty"),
            |_cap: &str, _method: &str, payload: &[u8]| Ok(payload.to_vec()),
        )
        .expect_err("empty instance name must be rejected");
    assert!(
        matches!(name_err, Error::InvalidManifest(_)),
        "expected InvalidManifest, got {name_err:?}"
    );

    let _active = kernel
        .register_host(
            "dup-host",
            support::provider_manifest("dup-host"),
            |_cap: &str, _method: &str, payload: &[u8]| Ok(payload.to_vec()),
        )
        .expect("register first host");
    let dup_err = kernel
        .register_host(
            "dup-host",
            support::provider_manifest("dup-host"),
            |_cap: &str, _method: &str, payload: &[u8]| Ok(payload.to_vec()),
        )
        .expect_err("duplicate active host name must fail");
    assert_eq!(dup_err, Error::DuplicateInstance("dup-host".into()));

    let mut tight = Kernel::new(Limits {
        max_instances: 1,
        ..Limits::default()
    })
    .expect("tight kernel");
    let first_id = tight
        .register_host(
            "singleton",
            support::provider_manifest("singleton"),
            |_cap: &str, _method: &str, payload: &[u8]| Ok(payload.to_vec()),
        )
        .expect("register first singleton");
    let old_handle = tight.capability(first_id, "echo").expect("old handle");

    let quota_err = tight
        .register_host(
            "second",
            support::provider_manifest("second"),
            |_cap: &str, _method: &str, payload: &[u8]| Ok(payload.to_vec()),
        )
        .expect_err("max_instances = 1 must block second live host");
    assert!(
        matches!(quota_err, Error::ResourceLimit(_)),
        "expected ResourceLimit, got {quota_err:?}"
    );

    support::stop(&mut tight, first_id).expect("stop first singleton");
    assert_eq!(
        tight.snapshot(first_id).expect("retained history").phase,
        Phase::Ended
    );

    let reincarnated_id = tight
        .register_host(
            "singleton",
            support::provider_manifest("singleton"),
            |_cap: &str, _method: &str, payload: &[u8]| Ok([b"v2:", payload].concat()),
        )
        .expect("ended history must not block re-registering the same name");
    assert_ne!(reincarnated_id, first_id);
    assert_eq!(
        support::call(&mut tight, reincarnated_id, "record", b"hi").expect("new incarnation"),
        b"v2:hi"
    );

    let old_op = tight.submit(&old_handle, "record", b"stale".to_vec());
    let old_result = match old_op {
        Ok(op) => futures::executor::block_on(support::wait(&mut tight, op)),
        Err(err) => Err(err),
    };
    assert_eq!(old_result, Err(Error::Revoked));

    let mut restricted =
        Kernel::with_policy(Limits::default(), BehaviorPolicy::default()).expect("restricted");
    let host_id = restricted
        .register_host(
            "restricted-host",
            support::provider_manifest("restricted-host"),
            |_cap: &str, _method: &str, payload: &[u8]| Ok([b"ok:", payload].concat()),
        )
        .expect("host explicitly registers host provider under deny-all policy");
    let consumer_artifact = restricted
        .install(
            support::consumer_manifest("consumer", false),
            &support::component(""),
        )
        .expect("install consumer");

    let request = AssemblyRequest::new(["consumer"])
        .allow_start(InstanceCandidate::new("consumer", consumer_artifact))
        .allow_existing(host_id);
    let assemble_err = restricted
        .assemble(request.clone())
        .expect_err("ungranted existing host must be denied by assemble");
    assert!(
        matches!(
            assemble_err,
            AssemblyError::Kernel(Error::BehaviorDenied { .. })
        ),
        "expected BehaviorDenied from assemble, got {assemble_err:?}"
    );

    let activate_err = restricted
        .activate(vec![
            support::spec("consumer", consumer_artifact)
                .bind("dep", BindingTarget::Existing(host_id)),
        ])
        .expect_err("ungranted existing host must be denied on activate submission");
    assert!(
        matches!(activate_err, Error::BehaviorDenied { .. }),
        "expected BehaviorDenied from activate, got {activate_err:?}"
    );

    restricted
        .grant_existing(host_id)
        .expect("grant existing host");
    let plan = restricted
        .assemble(request)
        .expect("assemble succeeds after grant_existing");
    assert_eq!(plan.reused(), &[host_id]);

    let ids = support::activate(
        &mut restricted,
        vec![
            support::spec("consumer", consumer_artifact)
                .bind("dep", BindingTarget::Existing(host_id)),
        ],
    )
    .expect("activate succeeds after grant_existing");
    let out = support::call(&mut restricted, ids[0], "run", b"go").expect("delegated call");
    assert_eq!(out, b"ok:go");
}

#[test]
fn host_provider_enforces_manifest_dispatch_deadline_and_payload_limits() {
    let mut kernel = Kernel::new(Limits {
        max_payload_bytes: 16,
        call_timeout: Duration::from_millis(20),
        ..Limits::default()
    })
    .expect("kernel");

    let entered = Arc::new(AtomicUsize::new(0));
    let entered_clone = Arc::clone(&entered);
    let host_id = kernel
        .register_host(
            "bounded-host",
            support::provider_manifest("bounded-host"),
            move |_cap: &str, method: &str, payload: &[u8]| {
                entered_clone.fetch_add(1, Ordering::SeqCst);
                match (method, payload) {
                    ("record", b"app-err") => Err(b"denied".to_vec()),
                    ("record", b"big-ok") => Ok(vec![b'x'; 17]),
                    ("record", b"big-err") => Err(vec![b'e'; 17]),
                    ("record", b"slow") => {
                        thread::sleep(Duration::from_millis(45));
                        Ok(b"late".to_vec())
                    }
                    _ => Ok(payload.to_vec()),
                }
            },
        )
        .expect("register bounded host");

    let unknown = support::call(&mut kernel, host_id, "undeclared-cmd", b"x")
        .expect_err("undeclared command must fail before entering callback");
    assert!(
        matches!(unknown, Error::UnknownCommand { .. }),
        "expected UnknownCommand, got {unknown:?}"
    );
    assert_eq!(entered.load(Ordering::SeqCst), 0);

    let too_large_req = support::call(&mut kernel, host_id, "record", &[b'a'; 17])
        .expect_err("oversized request must be rejected");
    assert_eq!(
        too_large_req,
        Error::PayloadTooLarge {
            limit: 16,
            actual: 17,
        }
    );
    assert_eq!(entered.load(Ordering::SeqCst), 0);

    let app_err = support::call(&mut kernel, host_id, "record", b"app-err")
        .expect_err("application error must propagate");
    assert_eq!(app_err, Error::Application(b"denied".to_vec()));
    assert_eq!(
        kernel.snapshot(host_id).expect("snapshot").phase,
        Phase::Running
    );

    let big_ok = support::call(&mut kernel, host_id, "record", b"big-ok")
        .expect_err("oversized Ok response must fail");
    assert_eq!(
        big_ok,
        Error::PayloadTooLarge {
            limit: 16,
            actual: 17,
        }
    );

    let big_err = support::call(&mut kernel, host_id, "record", b"big-err")
        .expect_err("oversized Err response must fail");
    assert_eq!(
        big_err,
        Error::PayloadTooLarge {
            limit: 16,
            actual: 17,
        }
    );

    let timeout = support::call(&mut kernel, host_id, "record", b"slow")
        .expect_err("expired deadline after host callback must fail");
    assert_eq!(timeout, Error::DeadlineExceeded);

    let consumer_artifact = kernel
        .install(
            support::consumer_manifest("consumer", false),
            &support::component(""),
        )
        .expect("install consumer");
    let consumer_id = support::activate(
        &mut kernel,
        vec![
            support::spec("consumer", consumer_artifact)
                .bind("dep", BindingTarget::Existing(host_id)),
        ],
    )
    .expect("activate consumer")[0];

    let remote_big_ok = support::call(&mut kernel, consumer_id, "run", b"big-ok")
        .expect_err("delegated oversized Ok must map to RemotePayloadTooLarge");
    assert_eq!(remote_big_ok, Error::RemotePayloadTooLarge);

    let remote_big_err = support::call(&mut kernel, consumer_id, "run", b"big-err")
        .expect_err("delegated oversized Err must map to RemotePayloadTooLarge");
    assert_eq!(remote_big_err, Error::RemotePayloadTooLarge);
}

#[test]
fn host_provider_call_panic_is_isolated_and_preserves_wasm_consumer() {
    let mut kernel = Kernel::new(Limits::default()).expect("kernel");

    let direct_dropped = Arc::new(AtomicBool::new(false));
    let direct_id = kernel
        .register_host(
            "panic-direct",
            support::provider_manifest("panic-direct"),
            TrackingHost {
                on_call: |_cap: &str, _method: &str, _payload: &[u8]| -> Result<Vec<u8>, Vec<u8>> {
                    panic!("{}", "故障!".repeat(400));
                },
                on_stop: || Ok(()),
                stopped: Arc::new(AtomicBool::new(false)),
                dropped: Arc::clone(&direct_dropped),
            },
        )
        .expect("register direct panic host");
    let direct_handle = kernel.capability(direct_id, "echo").expect("direct handle");

    let err = support::call(&mut kernel, direct_id, "record", b"boom")
        .expect_err("direct panic must return Fault");
    match &err {
        Error::Fault {
            instance,
            kind,
            message,
        } => {
            assert_eq!(*instance, direct_id);
            assert_eq!(*kind, FaultKind::Trap);
            assert!(!message.is_empty());
            assert!(message.len() <= 1024);
            assert!(message.starts_with("故障!"));
        }
        other => panic!("expected Error::Fault for direct panic, got {other:?}"),
    }
    let snap = kernel.snapshot(direct_id).expect("direct panic snapshot");
    assert_eq!(snap.phase, Phase::Ended);
    assert_eq!(snap.termination, Some(Termination::Faulted));
    assert!(!snap.in_flight);
    assert_eq!(snap.last_error, Some(err));
    assert!(direct_dropped.load(Ordering::SeqCst));

    let stale = match kernel.submit(&direct_handle, "record", b"after".to_vec()) {
        Ok(op) => futures::executor::block_on(support::wait(&mut kernel, op)),
        Err(e) => Err(e),
    };
    assert_eq!(stale, Err(Error::Revoked));

    let delegated_dropped = Arc::new(AtomicBool::new(false));
    let delegated_id = kernel
        .register_host(
            "panic-delegated",
            support::provider_manifest("panic-delegated"),
            TrackingHost {
                on_call: |_cap: &str, _method: &str, _payload: &[u8]| -> Result<Vec<u8>, Vec<u8>> {
                    panic!("delegated boom");
                },
                on_stop: || Ok(()),
                stopped: Arc::new(AtomicBool::new(false)),
                dropped: Arc::clone(&delegated_dropped),
            },
        )
        .expect("register delegated panic host");
    let delegated_handle = kernel
        .capability(delegated_id, "echo")
        .expect("delegated handle");

    let consumer_artifact = kernel
        .install(
            support::consumer_manifest("consumer", false),
            &support::component(""),
        )
        .expect("install consumer");
    let consumer_id = support::activate(
        &mut kernel,
        vec![
            support::spec("consumer", consumer_artifact)
                .bind("dep", BindingTarget::Existing(delegated_id)),
        ],
    )
    .expect("activate consumer")[0];

    let delegated_err = support::call(&mut kernel, consumer_id, "run", b"trigger")
        .expect_err("Wasm consumer forwarding CallError::Fault maps to Error::Runtime");
    assert!(
        matches!(delegated_err, Error::Runtime(_)),
        "expected Error::Runtime, got {delegated_err:?}"
    );

    let delegated_snap = kernel
        .snapshot(delegated_id)
        .expect("delegated panic snapshot");
    assert_eq!(delegated_snap.phase, Phase::Ended);
    assert_eq!(delegated_snap.termination, Some(Termination::Faulted));
    assert!(!delegated_snap.in_flight);
    assert!(delegated_dropped.load(Ordering::SeqCst));

    let consumer_alive = support::call(&mut kernel, consumer_id, "echo", b"still-alive")
        .expect("Wasm consumer Store must remain usable after host provider panic");
    assert_eq!(consumer_alive, b"still-alive");

    let stale_delegated = match kernel.submit(&delegated_handle, "record", b"after".to_vec()) {
        Ok(op) => futures::executor::block_on(support::wait(&mut kernel, op)),
        Err(e) => Err(e),
    };
    assert_eq!(stale_delegated, Err(Error::Revoked));
}

#[test]
fn host_provider_stop_protection_business_error_and_panic_isolation() {
    let mut kernel = Kernel::new(Limits {
        max_payload_bytes: 16,
        ..Limits::default()
    })
    .expect("kernel");

    let clean_stopped = Arc::new(AtomicBool::new(false));
    let clean_dropped = Arc::new(AtomicBool::new(false));
    let host_id = kernel
        .register_host(
            "clean-host",
            support::provider_manifest("clean-host"),
            TrackingHost {
                on_call: |_cap: &str, _method: &str, payload: &[u8]| Ok(payload.to_vec()),
                on_stop: || Ok(()),
                stopped: Arc::clone(&clean_stopped),
                dropped: Arc::clone(&clean_dropped),
            },
        )
        .expect("register clean host");
    let host_handle = kernel.capability(host_id, "echo").expect("host handle");

    let consumer_artifact = kernel
        .install(
            support::consumer_manifest("consumer", false),
            &support::component(""),
        )
        .expect("install consumer");
    let consumer_id = support::activate(
        &mut kernel,
        vec![
            support::spec("consumer", consumer_artifact)
                .bind("dep", BindingTarget::Existing(host_id)),
        ],
    )
    .expect("activate consumer")[0];

    let blocked = kernel
        .stop(host_id)
        .expect_err("stop must fail while consumer is bound");
    assert_eq!(blocked, Error::HasConsumers(vec![consumer_id]));

    support::stop(&mut kernel, consumer_id).expect("stop consumer");
    support::stop(&mut kernel, host_id).expect("stop host cleanly");
    assert!(clean_stopped.load(Ordering::SeqCst));
    assert!(clean_dropped.load(Ordering::SeqCst));
    let clean_snap = kernel.snapshot(host_id).expect("clean snapshot");
    assert_eq!(clean_snap.phase, Phase::Ended);
    assert_eq!(clean_snap.termination, Some(Termination::Clean));
    assert!(!clean_snap.in_flight);

    let revoked = match kernel.submit(&host_handle, "record", b"after".to_vec()) {
        Ok(op) => futures::executor::block_on(support::wait(&mut kernel, op)),
        Err(e) => Err(e),
    };
    assert_eq!(revoked, Err(Error::Revoked));

    let err_dropped = Arc::new(AtomicBool::new(false));
    let err_host_id = kernel
        .register_host(
            "stop-app-err",
            support::provider_manifest("stop-app-err"),
            TrackingHost {
                on_call: |_cap: &str, _method: &str, payload: &[u8]| Ok(payload.to_vec()),
                on_stop: || Err(b"flush failed".to_vec()),
                stopped: Arc::new(AtomicBool::new(false)),
                dropped: Arc::clone(&err_dropped),
            },
        )
        .expect("register stop-err host");
    let stop_err = support::stop(&mut kernel, err_host_id)
        .expect_err("stop business error must be returned");
    assert_eq!(stop_err, Error::Application(b"flush failed".to_vec()));
    assert!(err_dropped.load(Ordering::SeqCst));
    let err_snap = kernel.snapshot(err_host_id).expect("stop-err snapshot");
    assert_eq!(err_snap.phase, Phase::Ended);
    assert_eq!(err_snap.termination, Some(Termination::Faulted));
    assert!(!err_snap.in_flight);
    assert_eq!(err_snap.last_error, Some(Error::Application(Vec::new())));

    let big_err_dropped = Arc::new(AtomicBool::new(false));
    let big_err_host_id = kernel
        .register_host(
            "stop-big-err",
            support::provider_manifest("stop-big-err"),
            TrackingHost {
                on_call: |_cap: &str, _method: &str, payload: &[u8]| Ok(payload.to_vec()),
                on_stop: || Err(vec![b'z'; 32]),
                stopped: Arc::new(AtomicBool::new(false)),
                dropped: Arc::clone(&big_err_dropped),
            },
        )
        .expect("register stop-big-err host");
    let big_stop_err = support::stop(&mut kernel, big_err_host_id)
        .expect_err("oversized stop error must fail with PayloadTooLarge");
    assert_eq!(
        big_stop_err,
        Error::PayloadTooLarge {
            limit: 16,
            actual: 32,
        }
    );
    assert!(big_err_dropped.load(Ordering::SeqCst));
    let big_err_snap = kernel
        .snapshot(big_err_host_id)
        .expect("stop-big-err snapshot");
    assert_eq!(big_err_snap.phase, Phase::Ended);
    assert_eq!(big_err_snap.termination, Some(Termination::Faulted));
    assert!(!big_err_snap.in_flight);
    assert_eq!(
        big_err_snap.last_error,
        Some(Error::PayloadTooLarge {
            limit: 16,
            actual: 32,
        })
    );

    let panic_dropped = Arc::new(AtomicBool::new(false));
    let panic_host_id = kernel
        .register_host(
            "stop-panic",
            support::provider_manifest("stop-panic"),
            TrackingHost {
                on_call: |_cap: &str, _method: &str, payload: &[u8]| Ok(payload.to_vec()),
                on_stop: || -> Result<(), Vec<u8>> {
                    panic!("{}", "停机!".repeat(400));
                },
                stopped: Arc::new(AtomicBool::new(false)),
                dropped: Arc::clone(&panic_dropped),
            },
        )
        .expect("register stop-panic host");
    let stop_panic = support::stop(&mut kernel, panic_host_id)
        .expect_err("stop panic must be converted to Fault");
    match &stop_panic {
        Error::Fault {
            instance,
            kind,
            message,
        } => {
            assert_eq!(*instance, panic_host_id);
            assert_eq!(*kind, FaultKind::Trap);
            assert!(!message.is_empty());
            assert!(message.len() <= 1024);
            assert!(message.starts_with("停机!"));
        }
        other => panic!("expected Error::Fault for stop panic, got {other:?}"),
    }
    assert!(panic_dropped.load(Ordering::SeqCst));
    let panic_snap = kernel
        .snapshot(panic_host_id)
        .expect("stop-panic snapshot");
    assert_eq!(panic_snap.phase, Phase::Ended);
    assert_eq!(panic_snap.termination, Some(Termination::Faulted));
    assert!(!panic_snap.in_flight);
    assert_eq!(panic_snap.last_error, Some(stop_panic));
}
