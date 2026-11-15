mod support;

use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    sync::{Arc, Mutex},
};

use futures::executor::block_on;
use ostler::{
    BindingTarget, CancelResult, Error, InstanceSpec, Kernel, Limits, Manifest, ProfileOutcome,
    ProfilePhase, Profiler,
};
use tracing::{
    Dispatch, Event, Subscriber,
    field::{Field, Visit},
    span::{Attributes, Id, Record},
};
use tracing_subscriber::{Layer, layer::Context, prelude::*, registry::LookupSpan};

type Fields = BTreeMap<String, String>;

#[derive(Default)]
struct Values(Fields);

impl Visit for Values {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.0.insert(field.name().into(), value.into());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.0.insert(field.name().into(), format!("{value:?}"));
    }
}

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<Fields>>>);

impl<S> Layer<S> for Capture
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(&self, attributes: &Attributes<'_>, id: &Id, context: Context<'_, S>) {
        let mut values = Values::default();
        attributes.record(&mut values);
        context.span(id).unwrap().extensions_mut().insert(values);
    }

    fn on_record(&self, id: &Id, record: &Record<'_>, context: Context<'_, S>) {
        let span = context.span(id).unwrap();
        let mut extensions = span.extensions_mut();
        record.record(extensions.get_mut::<Values>().unwrap());
    }

    fn on_event(&self, event: &Event<'_>, context: Context<'_, S>) {
        if event.metadata().target() != "ostler" {
            return;
        }
        let mut values = Values::default();
        if let Some(scope) = context.event_scope(event) {
            for span in scope.from_root() {
                if let Some(fields) = span.extensions().get::<Values>() {
                    values.0.extend(fields.0.clone());
                }
            }
        }
        event.record(&mut values);
        values
            .0
            .insert("event_level".into(), event.metadata().level().to_string());
        self.0.lock().unwrap().push(values.0);
    }
}

impl Capture {
    fn dispatch(&self) -> Dispatch {
        Dispatch::new(tracing_subscriber::registry().with(self.clone()))
    }

    fn events(&self) -> Vec<Fields> {
        self.0.lock().unwrap().clone()
    }

    fn terminal(&self, phase: &str) -> Vec<Fields> {
        self.events()
            .into_iter()
            .filter(|event| {
                event.get("phase").is_some_and(|value| value == phase)
                    && event.contains_key("outcome")
            })
            .collect()
    }
}

fn in_request<T>(dispatch: &Dispatch, request: &str, work: impl FnOnce() -> T) -> T {
    tracing::dispatcher::with_default(dispatch, || {
        tracing::debug_span!("host_request", request).in_scope(work)
    })
}

fn install(kernel: &mut Kernel, name: &str) -> ostler::ArtifactId {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples/packages")
        .join(name)
        .join("plugin.wasm");
    let bytes = fs::read(path).unwrap();
    kernel
        .install(Manifest::from_wasm(&bytes).unwrap(), &bytes)
        .unwrap()
}

fn wait<T>(kernel: &mut Kernel, operation: ostler::Operation<T>) -> ostler::Result<T> {
    block_on(kernel.drive());
    block_on(operation.wait())
}

fn uppercase() -> (Kernel, ostler::CapabilityHandle) {
    let mut kernel = Kernel::new(Limits {
        queue_capacity: 4,
        ..Limits::default()
    })
    .unwrap();
    let artifact = install(&mut kernel, "uppercase");
    let startup = kernel
        .activate(vec![InstanceSpec::new("formatter", artifact)])
        .unwrap();
    let instance = wait(&mut kernel, startup).unwrap()[0];
    let handle = kernel.capability(instance, "example:uppercase").unwrap();
    (kernel, handle)
}

fn outcome(event: &Fields, expected: &str) -> bool {
    event
        .get("outcome")
        .is_some_and(|value| value.eq_ignore_ascii_case(expected))
}

#[test]
fn requests_sharing_a_worker_keep_their_subscriber_when_driven_on_another_thread() {
    let (mut kernel, handle) = uppercase();
    let first = Capture::default();
    let second = Capture::default();
    let driver = Capture::default();
    let first_operation = in_request(&first.dispatch(), "first", || {
        kernel
            .submit(&handle, "convert", b"private-first-body".to_vec())
            .unwrap()
    });
    let second_operation = in_request(&second.dispatch(), "second", || {
        kernel
            .submit(&handle, "convert", b"private-second-body".to_vec())
            .unwrap()
    });
    let driver_dispatch = driver.dispatch();
    let kernel = std::thread::spawn(move || {
        tracing::dispatcher::with_default(&driver_dispatch, || block_on(kernel.drive()));
        kernel
    })
    .join()
    .unwrap();
    assert_eq!(
        block_on(first_operation.wait()).unwrap(),
        b"PRIVATE-FIRST-BODY"
    );
    assert_eq!(
        block_on(second_operation.wait()).unwrap(),
        b"PRIVATE-SECOND-BODY"
    );
    for (capture, request) in [(&first, "first"), (&second, "second")] {
        let ended = capture.terminal("call");
        assert_eq!(
            ended.len(),
            1,
            "exactly one result for {request}: {ended:?}"
        );
        assert!(outcome(&ended[0], "success"));
        assert_eq!(ended[0].get("request").map(String::as_str), Some(request));
        assert_eq!(ended[0].get("method").map(String::as_str), Some("convert"));
        let text = format!("{:?}", capture.events());
        assert!(!text.contains("private-first-body") && !text.contains("private-second-body"));
    }
    assert!(
        driver.terminal("call").is_empty(),
        "driver must not steal request events"
    );
    drop(kernel);
}

#[test]
fn cancellation_observer_drop_and_driver_drop_have_distinct_terminal_results() {
    let (mut kernel, handle) = uppercase();
    let capture = Capture::default();
    let dispatch = capture.dispatch();
    let cancelled = in_request(&dispatch, "cancelled", || {
        kernel
            .submit(&handle, "convert", b"cancelled".to_vec())
            .unwrap()
    });
    assert_eq!(cancelled.cancel(), CancelResult::QueuedCancelled);
    let surviving = in_request(&dispatch, "surviving", || {
        kernel
            .submit(&handle, "convert", b"surviving".to_vec())
            .unwrap()
    });
    assert_eq!(wait(&mut kernel, surviving).unwrap(), b"SURVIVING");
    assert_eq!(block_on(cancelled.wait()), Err(Error::Cancelled));
    drop(in_request(&dispatch, "unobserved", || {
        kernel
            .submit(&handle, "convert", b"unobserved".to_vec())
            .unwrap()
    }));
    block_on(kernel.drive());
    let abandoned = in_request(&dispatch, "abandoned", || {
        kernel
            .submit(&handle, "convert", b"abandoned".to_vec())
            .unwrap()
    });
    drop(kernel);
    assert_eq!(block_on(abandoned.wait()), Err(Error::DriverDropped));
    let ended = capture.terminal("call");
    for (request, expected) in [
        ("cancelled", "cancelled"),
        ("surviving", "success"),
        ("unobserved", "success"),
        ("abandoned", "interrupted"),
    ] {
        let results: Vec<_> = ended
            .iter()
            .filter(|event| event.get("request").is_some_and(|value| value == request))
            .collect();
        assert_eq!(
            results.len(),
            1,
            "one terminal state for {request}: {ended:?}"
        );
        assert!(outcome(results[0], expected), "{request}: {:?}", results[0]);
    }
}

#[test]
fn nested_plugin_calls_inherit_the_root_request_without_recording_business_bytes() {
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let uppercase = install(&mut kernel, "uppercase");
    let greeter = install(&mut kernel, "greeter");
    let startup = kernel
        .activate(vec![
            InstanceSpec::new("welcome", greeter)
                .bind("uppercase", BindingTarget::Batch("formatter".into())),
            InstanceSpec::new("formatter", uppercase),
        ])
        .unwrap();
    let ids = wait(&mut kernel, startup).unwrap();
    let handle = kernel.capability(ids[0], "example:greeter").unwrap();
    let capture = Capture::default();
    let operation = in_request(&capture.dispatch(), "greeting", || {
        kernel
            .submit(&handle, "greet", b"private-ada".to_vec())
            .unwrap()
    });
    assert_eq!(
        wait(&mut kernel, operation).unwrap(),
        b"Hello, PRIVATE-ADA!"
    );
    let nested = capture.terminal("nested_call");
    assert!(
        nested.iter().any(|event| {
            outcome(event, "success")
                && event
                    .get("request")
                    .is_some_and(|value| value == "greeting")
                && event.get("method").is_some_and(|value| value == "convert")
                && event
                    .get("capability")
                    .is_some_and(|value| value == "example:uppercase")
        }),
        "nested call must retain root identity: {nested:?}"
    );
    let text = format!("{:?}", capture.events());
    assert!(!text.contains("private-ada") && !text.contains("PRIVATE-ADA"));
}

#[test]
fn disabling_tracing_does_not_disable_failure_snapshots() {
    let profiler = Profiler::default();
    let capture = Capture::default();
    let dispatch = Dispatch::new(
        tracing_subscriber::registry()
            .with(capture.clone())
            .with(tracing_subscriber::filter::LevelFilter::OFF),
    );
    let result = tracing::dispatcher::with_default(&dispatch, || {
        Kernel::builder()
            .profiler(profiler.clone())
            .limits(Limits {
                max_instances: 0,
                ..Limits::default()
            })
            .prepare()
    });
    assert!(result.is_err());
    let snapshot = profiler.snapshot();
    assert!(snapshot.active.is_empty());
    assert!(snapshot.completed.iter().any(|record| {
        record.phase == ProfilePhase::Prepare && record.outcome == Some(ProfileOutcome::Failed)
    }));
    assert!(capture.events().is_empty());
}

#[test]
fn early_file_errors_are_observable_without_leaking_paths_or_requiring_a_kernel() {
    let capture = Capture::default();
    let dispatch = capture.dispatch();
    let result = tracing::dispatcher::with_default(&dispatch, || {
        Kernel::builder()
            .policy(ostler::BehaviorPolicy::default().allow_config_read())
            .config_file("/private-host-directory-that-does-not-exist/runtime.toml")
            .prepare()
    });
    assert!(result.is_err());
    assert!(
        capture
            .terminal("Prepare")
            .iter()
            .any(|event| outcome(event, "failed"))
    );
    assert!(
        capture
            .terminal("ConfigurationRead")
            .iter()
            .any(|event| outcome(event, "failed"))
    );
    assert!(!format!("{:?}", capture.events()).contains("private-host-directory"));
}

#[test]
fn warning_only_faults_keep_submitting_context_and_instance_without_debug_spans() {
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let artifact = kernel
        .install(
            support::provider_manifest("faulting"),
            &support::component(""),
        )
        .unwrap();
    let startup = kernel
        .activate(vec![InstanceSpec::new("faulting", artifact)])
        .unwrap();
    let instance = wait(&mut kernel, startup).unwrap()[0];
    let handle = kernel.capability(instance, "echo").unwrap();
    let capture = Capture::default();
    let dispatch = Dispatch::new(tracing_subscriber::registry().with(capture.clone()).with(
        tracing_subscriber::filter::filter_fn(|metadata| {
            metadata.target() != "ostler" || *metadata.level() <= tracing::Level::WARN
        }),
    ));
    let operation = in_request(&dispatch, "faulting-request", || {
        kernel
            .submit(&handle, "panic", b"do-not-log-this".to_vec())
            .unwrap()
    });
    assert!(
        matches!(wait(&mut kernel, operation), Err(Error::Fault { instance: id, .. }) if id == instance)
    );
    let ended = capture.terminal("call");
    assert_eq!(ended.len(), 1, "fault must produce one warning: {ended:?}");
    assert_eq!(
        ended[0].get("event_level").map(String::as_str),
        Some("WARN")
    );
    assert_eq!(
        ended[0].get("request").map(String::as_str),
        Some("faulting-request")
    );
    assert_eq!(ended[0].get("instance"), Some(&format!("{instance:?}")));
    assert_eq!(
        ended[0].get("error_kind").map(String::as_str),
        Some("fault")
    );
    let text = format!("{:?}", capture.events());
    assert!(!text.contains("do-not-log-this") && !text.contains("fixture entered"));
}

#[test]
fn lifecycle_logs_identify_kernels_independently_of_profiler_collection() {
    let bytes = fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/packages/uppercase/plugin.wasm"),
    )
    .unwrap();
    let manifest = Manifest::from_wasm(&bytes).unwrap();
    let mut first = Kernel::new(Limits::default()).unwrap();
    let mut second = Kernel::new(Limits::default()).unwrap();
    let capture = Capture::default();
    let dispatch = capture.dispatch();
    tracing::dispatcher::with_default(&dispatch, || {
        first.install(manifest.clone(), &bytes).unwrap();
        first.install(manifest.clone(), &bytes).unwrap();
        second.install(manifest, &bytes).unwrap();
    });
    let installed = capture.terminal("Install");
    assert_eq!(installed.len(), 3);
    let kernels: Vec<_> = installed
        .iter()
        .map(|event| {
            event
                .get("kernel")
                .expect("known kernel must be recorded")
                .parse::<u64>()
                .unwrap()
        })
        .collect();
    assert_eq!(
        kernels[0], kernels[1],
        "one kernel keeps its identity across installations"
    );
    assert_ne!(
        kernels[0], kernels[2],
        "different kernels must not share a diagnostic identity"
    );
}

#[test]
fn cleanup_failure_warns_with_identity_but_without_business_error_bytes() {
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let artifact = kernel
        .install(
            support::provider_manifest("stop-error"),
            &support::component("stop-error"),
        )
        .unwrap();
    let startup = kernel
        .activate(vec![InstanceSpec::new("stop-error", artifact)])
        .unwrap();
    let instance = wait(&mut kernel, startup).unwrap()[0];
    let capture = Capture::default();
    let dispatch = Dispatch::new(tracing_subscriber::registry().with(capture.clone()).with(
        tracing_subscriber::filter::filter_fn(|metadata| {
            metadata.target() != "ostler" || *metadata.level() <= tracing::Level::WARN
        }),
    ));
    let stop = in_request(&dispatch, "cleanup-request", || {
        kernel.stop(instance).unwrap()
    });
    assert!(
        matches!(wait(&mut kernel, stop), Err(Error::Application(bytes)) if bytes == b"stop failed")
    );
    assert_eq!(
        kernel.snapshot(instance).unwrap().termination,
        Some(ostler::Termination::Faulted)
    );
    let warnings = capture.events();
    assert_eq!(
        warnings.len(),
        1,
        "one cleanup summary without debug noise: {warnings:?}"
    );
    assert_eq!(
        warnings[0].get("event_level").map(String::as_str),
        Some("WARN")
    );
    assert_eq!(warnings[0].get("phase").map(String::as_str), Some("Stop"));
    assert_eq!(
        warnings[0].get("request").map(String::as_str),
        Some("cleanup-request")
    );
    assert_eq!(warnings[0].get("instance"), Some(&format!("{instance:?}")));
    assert_eq!(
        warnings[0].get("error_kind").map(String::as_str),
        Some("application")
    );
    assert!(!format!("{warnings:?}").contains("stop failed"));
}

#[test]
fn initialization_fault_warns_even_without_debug_lifecycle_spans() {
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let artifact = kernel
        .install(
            support::provider_manifest("init-trap"),
            &support::component("init-trap"),
        )
        .unwrap();
    let capture = Capture::default();
    let dispatch = Dispatch::new(tracing_subscriber::registry().with(capture.clone()).with(
        tracing_subscriber::filter::filter_fn(|metadata| {
            metadata.target() != "ostler" || *metadata.level() <= tracing::Level::WARN
        }),
    ));
    let startup = in_request(&dispatch, "activation-request", || {
        kernel
            .activate(vec![InstanceSpec::new("init-trap", artifact)])
            .unwrap()
    });
    let driver = Capture::default();
    let driver_dispatch = driver.dispatch();
    std::thread::spawn(move || {
        in_request(&driver_dispatch, "driver", || block_on(kernel.drive()));
    })
    .join()
    .unwrap();
    assert!(matches!(
        block_on(startup.wait()),
        Err(Error::ActivationFailed { .. })
    ));
    assert!(driver.terminal("Init").is_empty());
    assert!(capture.terminal("Init").iter().any(|event| {
        event
            .get("event_level")
            .is_some_and(|level| level == "WARN")
            && event.get("error_kind").is_some_and(|kind| kind == "fault")
            && event.contains_key("instance")
            && event
                .get("request")
                .is_some_and(|request| request == "activation-request")
            && outcome(event, "failed")
    }));
}
