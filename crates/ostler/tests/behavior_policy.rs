mod support;

use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use futures::executor::block_on;
use ostler::{
    AssemblyError, AssemblyRequest, BehaviorPolicy, BindingTarget, EnabledPlugins, Error,
    InstanceId, Kernel, LimitAllowance, Limits, ManagementError, PackageId, Phase, RuntimeConfig,
    RuntimeInstance,
};
use semver::Version;
use support::{activate, call, component, consumer_manifest, provider_manifest, spec, stop, wait};

fn scratch(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("behavior-policy-tests")
        .join(name);
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).expect("create scratch directory");
    path
}

fn write_package(dir: &Path, manifest: &str, wasm: &[u8]) {
    support::write_package(dir, manifest, wasm);
}

fn provider_toml(id: &str) -> String {
    toml::to_string(&provider_manifest(id)).expect("serialize manifest")
}

fn consumer_toml(id: &str) -> String {
    toml::to_string(&consumer_manifest(id, false)).expect("serialize manifest")
}

fn candidate(name: &str, id: &str, bindings: &[(&str, &str)]) -> RuntimeInstance {
    RuntimeInstance {
        name: name.into(),
        package: PackageId {
            id: id.into(),
            version: Version::new(1, 0, 0),
        },
        bindings: bindings
            .iter()
            .map(|(alias, target)| ((*alias).to_owned(), (*target).to_owned()))
            .collect(),
    }
}

fn config(
    packages: &[PathBuf], roots: &[&str], instances: Vec<RuntimeInstance>, allow_existing: &[&str],
) -> RuntimeConfig {
    RuntimeConfig {
        limits: Default::default(),
        collections: packages.iter().map(|path| path.join("collection.toml")).collect(),
        roots: roots.iter().map(|root| (*root).to_owned()).collect(),
        instances,
        allow_existing: allow_existing
            .iter()
            .map(|name| (*name).to_owned())
            .collect(),
    }
}

fn kernel_with(policy: BehaviorPolicy) -> Kernel {
    Kernel::with_policy(Limits::default(), policy).expect("restricted kernel")
}

fn loading_policy() -> BehaviorPolicy {
    BehaviorPolicy::default().allow_package_loading()
}

fn assert_denied(error: &Error, behavior: &str, target: Option<&str>) {
    match error {
        Error::BehaviorDenied {
            behavior: got,
            target: got_target,
        } => {
            assert_eq!(*got, behavior);
            assert_eq!(got_target.as_deref(), target);
        }
        other => panic!("expected BehaviorDenied for {behavior}, got {other:?}"),
    }
}

fn drive_configure(
    kernel: &mut Kernel, config: RuntimeConfig,
) -> Result<EnabledPlugins, ManagementError> {
    let operation = kernel.configure(config)?;
    block_on(wait(kernel, operation)).map_err(ManagementError::from)
}

fn assert_forwarded(
    kernel: &mut Kernel, caller: InstanceId, provider: InstanceId, payload: &[u8], count: u32,
) {
    let response = call(kernel, caller, "record", payload)
        .unwrap_or_else(|error| panic!("cross-plugin record failed: {error}"));
    assert_ne!(
        response, payload,
        "echoing the payload would not prove the provider ran"
    );
    assert_eq!(
        response,
        format!("provider:{count}:{}", String::from_utf8_lossy(payload)).into_bytes()
    );
    assert_eq!(
        call(kernel, provider, "count", b"").unwrap(),
        count.to_le_bytes()
    );
    let log = call(kernel, provider, "log", b"").unwrap();
    assert!(
        log.windows(payload.len()).any(|window| window == payload),
        "provider log {log:?} missing {payload:?}"
    );
}

#[test]
fn default_builder_denies_missing_config_file_before_io() {
    let relative = PathBuf::from(format!(
        "missing-behavior-policy-{}.toml",
        std::process::id()
    ));
    assert!(!relative.exists());
    match Kernel::builder().config_file(&relative).prepare() {
        Err(ManagementError::Kernel(error)) => {
            assert_denied(&error, "configuration file reading", None);
        }
        other => panic!("missing file must be a policy denial, not Io: {other:?}"),
    }
    assert!(!relative.exists());

    let missing = scratch("missing-config").join("runtime.toml");
    match Kernel::builder()
        .policy(BehaviorPolicy::default().allow_config_read())
        .config_file(&missing)
        .prepare()
    {
        Err(ManagementError::Io { path, source }) => {
            assert_eq!(path, missing);
            assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
        }
        other => panic!("an explicit read grant must surface Io, got {other:?}"),
    }
}

#[test]
fn default_policy_denies_missing_package_path_before_io() {
    let root = scratch("package-grant");
    let missing = root.join("absent");
    let allowed = root.join("allowed");
    let sibling = root.join("sibling");
    write_package(&allowed, &provider_toml("pkg.allowed"), &component(""));
    write_package(
        &sibling,
        &provider_toml("pkg.sibling"),
        &component("init-fail"),
    );
    let absolute_missing = std::path::absolute(&missing).unwrap();

    let mut denied = kernel_with(BehaviorPolicy::default());
    match denied.register(&missing) {
        Err(ManagementError::Kernel(error)) => assert_denied(
            &error,
            "package directory loading",
            Some(absolute_missing.display().to_string()).as_deref(),
        ),
        other => panic!("expected BehaviorDenied before Io, got {other:?}"),
    }
    let report = denied.load_packages([&missing, &sibling]);
    assert!(report.registered.is_empty());
    assert_eq!(report.failures.len(), 2);
    for failure in &report.failures {
        match &failure.error {
            ManagementError::Kernel(error) => assert_denied(
                error,
                "package directory loading",
                Some(
                    std::path::absolute(&failure.directory)
                        .unwrap()
                        .display()
                        .to_string(),
                )
                .as_deref(),
            ),
            other => panic!("load_packages must deny before Io, got {other:?}"),
        }
    }
    assert!(denied.packages().is_empty());
    assert!(!missing.exists());

    match Kernel::new(Limits::default()).unwrap().register(&missing) {
        Err(ManagementError::Io { path, source }) => {
            assert_eq!(path, missing.join("plugin.toml"));
            assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
        }
        other => panic!("Kernel::new keeps unrestricted loading, got {other:?}"),
    }

    let mut granted =
        kernel_with(BehaviorPolicy::default().allow_package_directory(allowed.clone()));
    let info = granted.register(&allowed).unwrap();
    assert_eq!(info.directory(), std::path::absolute(&allowed).unwrap());
    match granted.register(&sibling) {
        Err(ManagementError::Kernel(error)) => assert_denied(
            &error,
            "package directory loading",
            Some(std::path::absolute(&sibling).unwrap().display().to_string()).as_deref(),
        ),
        other => panic!("exact directory grant must not cover a sibling, got {other:?}"),
    }
    assert_eq!(granted.packages().len(), 1);
    let id = activate(&mut granted, vec![spec("shelf", info.artifact())]).unwrap()[0];
    assert_eq!(
        call(&mut granted, id, "record", b"granted").unwrap(),
        b"provider:1:granted"
    );
    assert_ne!(
        call(&mut granted, id, "record", b"granted").unwrap(),
        b"granted"
    );
}

#[test]
fn resolve_limits_accepts_legal_values_until_an_allowance_rejects_each_field() {
    let parsed = RuntimeConfig::parse(
        "[limits]\n\
         max_instances = 3\n\
         queue_capacity = 4\n\
         call_timeout_ms = 250\n\
         max_payload_bytes = 128\n\
         memory_bytes = 65536\n\
         max_history = 0\n",
    )
    .unwrap();
    let resolved = parsed.resolve_limits().unwrap();
    assert_eq!(
        resolved,
        Limits {
            max_instances: 3,
            queue_capacity: 4,
            call_timeout: Duration::from_millis(250),
            max_payload_bytes: 128,
            memory_bytes: 65_536,
            max_history: 0,
            ..Limits::default()
        }
    );
    assert_eq!(
        RuntimeConfig::parse("[limits]\ncall_timeout_ms = 0\n")
            .unwrap()
            .resolve_limits()
            .unwrap()
            .call_timeout,
        Duration::ZERO
    );
    let mut zero_instances = RuntimeConfig::default();
    zero_instances.limits.max_instances = Some(0);
    match zero_instances.resolve_limits() {
        Err(ManagementError::InvalidLimit { field }) => assert_eq!(field, "max_instances"),
        other => panic!("zero instances stay illegal, got {other:?}"),
    }

    let precise = Limits {
        call_timeout: Duration::new(1, 250_000),
        max_instances: 9,
        ..Limits::default()
    };
    let omitted = RuntimeConfig::default();
    assert_eq!(
        omitted
            .resolve_limits_with(&precise, None)
            .unwrap()
            .call_timeout,
        Duration::new(1, 250_000)
    );
    assert_eq!(
        omitted
            .resolve_limits_with(&precise, Some(&LimitAllowance::default()))
            .unwrap()
            .call_timeout,
        Duration::new(1, 250_000),
        "omission must keep sub-millisecond precision even under a closed allowance"
    );
    assert_eq!(
        RuntimeConfig::parse("[limits]\nmax_instances = 1000\n")
            .unwrap()
            .resolve_limits_with(&Limits::default(), None)
            .unwrap()
            .max_instances,
        1000
    );

    let defaults = Limits::default();
    for (field, assignment) in [
        (
            "max_instances",
            format!("max_instances = {}", defaults.max_instances),
        ),
        (
            "queue_capacity",
            format!("queue_capacity = {}", defaults.queue_capacity),
        ),
        ("call_timeout_ms", "call_timeout_ms = 5000".to_owned()),
        (
            "max_payload_bytes",
            format!("max_payload_bytes = {}", defaults.max_payload_bytes),
        ),
        (
            "memory_bytes",
            format!("memory_bytes = {}", defaults.memory_bytes),
        ),
        (
            "max_history",
            format!("max_history = {}", defaults.max_history),
        ),
    ] {
        let text = format!("[limits]\n{assignment}\n");
        match RuntimeConfig::parse(&text)
            .unwrap()
            .resolve_limits_with(&defaults, Some(&LimitAllowance::default()))
        {
            Err(ManagementError::LimitNotAllowed { field: got }) => assert_eq!(got, field),
            other => panic!("default allowance must reject explicit {field}, got {other:?}"),
        }
    }

    let missing = scratch("allowance-before-io").join("not-loaded");
    let mut requested = config(std::slice::from_ref(&missing), &["unused"], vec![], &[]);
    requested.limits.max_history = Some(1);
    match Kernel::builder()
        .policy(loading_policy())
        .limit_allowance(LimitAllowance::default())
        .config(requested)
        .prepare()
    {
        Err(ManagementError::LimitNotAllowed { field }) => assert_eq!(field, "max_history"),
        other => panic!("allowance must fail before package IO, got {other:?}"),
    }
    assert!(!missing.exists());
}

#[test]
fn builder_prepare_does_not_run_init_until_the_kernel_is_driven() {
    let root = scratch("prepare-init");
    let dir = root.join("failing");
    write_package(&dir, &provider_toml("pkg.fail"), &component("init-fail"));
    let mut requested = config(
        &[dir],
        &["will-fail"],
        vec![candidate("will-fail", "pkg.fail", &[])],
        &[],
    );
    requested.limits.max_instances = Some(4);
    let baseline = Limits {
        call_timeout: Duration::new(1, 250_000),
        ..Limits::default()
    };
    let (mut kernel, operation) = Kernel::builder()
        .policy(loading_policy())
        .limits(baseline.clone())
        .config(requested)
        .prepare()
        .unwrap();
    assert_eq!(kernel.limits().max_instances, 4);
    assert_eq!(kernel.limits().call_timeout, baseline.call_timeout);
    assert_eq!(kernel.limits().fuel, baseline.fuel);
    assert_eq!(kernel.packages().len(), 1);
    assert!(kernel.instances().is_empty());
    let queued = format!("{operation:?}");
    assert!(
        queued.contains("queued"),
        "prepare must only submit guest work, got {queued}"
    );

    let failed = block_on(wait(&mut kernel, operation)).unwrap_err();
    match failed {
        Error::ActivationFailed { cause, cleanup, .. } => {
            assert!(cleanup.is_empty(), "{cleanup:?}");
            assert_eq!(*cause, Error::Application(b"init failed".to_vec()));
        }
        other => panic!("init-fail must be reported only after driving, got {other:?}"),
    }
    let snapshot = kernel
        .instances()
        .into_iter()
        .find(|item| item.name == "will-fail")
        .unwrap();
    assert_eq!(snapshot.phase, Phase::Ended);
    assert!(
        kernel
            .instances()
            .iter()
            .all(|item| item.phase != Phase::Running)
    );
}

#[test]
fn granted_automatic_dependency_runs_a_real_record_count_call() {
    let root = scratch("auto-dependency");
    let provider_dir = root.join("counter");
    let caller_dir = root.join("caller");
    write_package(&provider_dir, &provider_toml("pkg.counter"), &component(""));
    write_package(
        &caller_dir,
        &consumer_toml("pkg.caller"),
        &component("forward"),
    );
    let requested = config(
        &[provider_dir.clone(), caller_dir.clone()],
        &["caller-beta"],
        vec![
            candidate("counter-alpha", "pkg.counter", &[]),
            candidate("caller-beta", "pkg.caller", &[]),
        ],
        &[],
    );

    let mut closed = kernel_with(loading_policy());
    match closed.configure(requested.clone()) {
        Err(ManagementError::Assembly(AssemblyError::Kernel(error))) => {
            assert_denied(
                &error,
                "automatic dependency startup",
                Some("counter-alpha"),
            );
        }
        other => panic!("non-root auto dependency must be denied, got {other:?}"),
    }
    assert!(
        closed.instances().is_empty(),
        "denial must not submit guest work"
    );
    assert!(closed.packages().is_empty(), "planning denial must not compile packages");

    let mut opened = kernel_with(loading_policy().allow_dependency_start());
    let enabled = drive_configure(&mut opened, requested).unwrap();
    let caller = enabled.instance("caller-beta").unwrap();
    let counter = enabled.instance("counter-alpha").unwrap();
    assert!(enabled.reused().is_empty());
    assert_forwarded(&mut opened, caller, counter, b"via-auto", 1);
    assert_forwarded(&mut opened, caller, counter, b"again", 2);
}

#[test]
fn explicit_non_root_bind_is_denied_but_listed_roots_and_low_level_batch_start() {
    let root = scratch("explicit-bind");
    let provider_dir = root.join("counter");
    let caller_dir = root.join("caller");
    write_package(&provider_dir, &provider_toml("pkg.counter"), &component(""));
    write_package(
        &caller_dir,
        &consumer_toml("pkg.caller"),
        &component("forward"),
    );
    let mut host = kernel_with(loading_policy());
    let bound = config(
        &[provider_dir.clone(), caller_dir.clone()],
        &["caller-beta"],
        vec![
            candidate("counter-alpha", "pkg.counter", &[]),
            candidate("caller-beta", "pkg.caller", &[("dep", "counter-alpha")]),
        ],
        &[],
    );
    match host.configure(bound) {
        Err(ManagementError::Assembly(AssemblyError::Kernel(error))) => {
            assert_denied(
                &error,
                "automatic dependency startup",
                Some("counter-alpha"),
            );
        }
        other => panic!("explicit bind must not bypass the non-root rule, got {other:?}"),
    }
    assert!(host.instances().is_empty());

    let enabled = drive_configure(
        &mut host,
        config(
            &[provider_dir, caller_dir],
            &["caller-beta", "counter-alpha"],
            vec![
                candidate("counter-alpha", "pkg.counter", &[]),
                candidate("caller-beta", "pkg.caller", &[("dep", "counter-alpha")]),
            ],
            &[],
        ),
    )
    .unwrap();
    assert_forwarded(
        &mut host,
        enabled.instance("caller-beta").unwrap(),
        enabled.instance("counter-alpha").unwrap(),
        b"both-roots",
        1,
    );

    let mut low = kernel_with(BehaviorPolicy::default());
    match low.register(root.join("absent")) {
        Err(ManagementError::Kernel(error)) => {
            assert_eq!(
                match error {
                    Error::BehaviorDenied { behavior, .. } => behavior,
                    other => panic!("{other:?}"),
                },
                "package directory loading"
            );
        }
        other => panic!("{other:?}"),
    }
    let provider = low
        .install(provider_manifest("counter"), &component(""))
        .unwrap();
    let caller = low
        .install(consumer_manifest("caller", false), &component("forward"))
        .unwrap();
    let ids = activate(
        &mut low,
        vec![
            spec("counter-alpha", provider),
            spec("caller-beta", caller).bind("dep", BindingTarget::Batch("counter-alpha".into())),
        ],
    )
    .unwrap();
    assert_forwarded(&mut low, ids[1], ids[0], b"low-level", 1);
}

#[test]
fn existing_reuse_is_denied_at_each_entry_and_stop_keeps_the_provider() {
    let root = scratch("existing-reuse");
    let provider_dir = root.join("provider");
    let caller_dir = root.join("caller");
    write_package(&provider_dir, &provider_toml("pkg.hub"), &component(""));
    write_package(
        &caller_dir,
        &consumer_toml("pkg.leaf"),
        &component("forward,cleanup-a"),
    );

    let mut closed = kernel_with(loading_policy());
    closed.register(&caller_dir).unwrap();
    let provider_receipt = drive_configure(
        &mut closed,
        config(
            &[provider_dir.clone(), caller_dir.clone()],
            &["keeper"],
            vec![candidate("keeper", "pkg.hub", &[])],
            &[],
        ),
    )
    .unwrap();
    let keeper = provider_receipt.instance("keeper").unwrap();
    let caller_artifact = closed
        .packages()
        .into_iter()
        .find(|package| package.identity().id == "pkg.leaf")
        .unwrap()
        .artifact();
    let reuse_config = config(
        &[],
        &["leaf"],
        vec![candidate("leaf", "pkg.leaf", &[("dep", "keeper")])],
        &["keeper"],
    );
    match reuse_config.assembly_request(&closed, &[]) {
        Err(ManagementError::Kernel(error)) => {
            assert_denied(
                &error,
                "existing instance reuse",
                Some(format!("{keeper:?}")).as_deref(),
            );
        }
        other => panic!("assembly_request must deny existing reuse, got {other:?}"),
    }
    match closed.configure(reuse_config) {
        Err(ManagementError::Kernel(error)) => {
            assert_denied(
                &error,
                "existing instance reuse",
                Some(format!("{keeper:?}")).as_deref(),
            );
        }
        other => panic!("configure must deny existing reuse, got {other:?}"),
    }
    match closed.assemble(
        AssemblyRequest::new(["leaf"])
            .allow_start(spec("leaf", caller_artifact).bind("dep", BindingTarget::Existing(keeper)))
            .allow_existing(keeper),
    ) {
        Err(AssemblyError::Kernel(error)) => {
            assert_denied(
                &error,
                "existing instance reuse",
                Some(format!("{keeper:?}")).as_deref(),
            );
        }
        other => panic!("assemble must deny existing reuse, got {other:?}"),
    }
    match closed.activate(vec![
        spec("leaf", caller_artifact).bind("dep", BindingTarget::Existing(keeper)),
    ]) {
        Err(error) => {
            assert_denied(
                &error,
                "existing instance reuse",
                Some(format!("{keeper:?}")).as_deref(),
            );
        }
        other => panic!("activate must deny existing reuse, got {other:?}"),
    }
    assert_eq!(closed.snapshot(keeper).unwrap().phase, Phase::Running);
    assert_eq!(closed.instances().len(), 1);

    let mut generation = kernel_with(loading_policy());
    generation.register(&caller_dir).unwrap();
    let started = drive_configure(
        &mut generation,
        config(
            &[provider_dir.clone(), caller_dir.clone()],
            &["keeper", "other"],
            vec![
                candidate("keeper", "pkg.hub", &[]),
                candidate("other", "pkg.hub", &[]),
            ],
            &[],
        ),
    )
    .unwrap();
    let provider = started.instance("keeper").unwrap();
    let other = started.instance("other").unwrap();
    let caller_artifact = generation
        .packages()
        .into_iter()
        .find(|package| package.identity().id == "pkg.leaf")
        .unwrap()
        .artifact();
    let reuse = config(
        &[],
        &["leaf"],
        vec![candidate("leaf", "pkg.leaf", &[("dep", "keeper")])],
        &["keeper"],
    );
    match reuse.assembly_request(&generation, &[]) {
        Err(ManagementError::Kernel(error)) => {
            assert_denied(
                &error,
                "existing instance reuse",
                Some(format!("{provider:?}")).as_deref(),
            );
        }
        other => panic!("a running provider is not reusable before grant_existing, got {other:?}"),
    }
    match generation.activate(vec![
        spec("leaf", caller_artifact).bind("dep", BindingTarget::Existing(provider)),
    ]) {
        Err(error) => assert_denied(
            &error,
            "existing instance reuse",
            Some(format!("{provider:?}")).as_deref(),
        ),
        other => panic!("direct activate must deny before grant_existing, got {other:?}"),
    }
    match generation.grant_existing(keeper) {
        Err(Error::UnknownInstance) => {}
        other => panic!("a foreign incarnation cannot be granted, got {other:?}"),
    }
    assert_eq!(generation.instances().len(), 2);
    generation
        .grant_existing(provider)
        .expect("this kernel's running id");
    assert_eq!(
        generation.instances().len(),
        2,
        "grant_existing must not start a consumer or rewrite bindings"
    );
    match generation.activate(vec![
        spec("side", caller_artifact).bind("dep", BindingTarget::Existing(other)),
    ]) {
        Err(error) => assert_denied(
            &error,
            "existing instance reuse",
            Some(format!("{other:?}")).as_deref(),
        ),
        other => panic!("an ungranted running provider must stay denied, got {other:?}"),
    }
    match config(
        &[],
        &["leaf"],
        vec![candidate("leaf", "pkg.leaf", &[("dep", "keeper")])],
        &[],
    )
    .assembly_request(&generation, &[])
    {
        Err(ManagementError::TargetNotAllowed { target, .. }) => assert_eq!(target, "keeper"),
        other => panic!("grant_existing must not insert an AssemblyRequest entry, got {other:?}"),
    }
    let operation = generation.configure(reuse).unwrap();
    assert!(
        format!("{operation:?}").contains("queued"),
        "granted reuse still must not run before drive: {operation:?}"
    );
    let enabled = block_on(wait(&mut generation, operation)).unwrap();
    let leaf = enabled.instance("leaf").unwrap();
    assert_eq!(enabled.reused(), &[provider]);
    assert_forwarded(&mut generation, leaf, provider, b"granted", 1);
    assert_eq!(
        call(&mut generation, other, "count", b"").unwrap(),
        0u32.to_le_bytes()
    );
    let stopped = block_on(generation.stop_batch(&enabled));
    assert!(stopped.is_success(), "{stopped:?}");
    stop(&mut generation, provider).unwrap();
    assert_eq!(generation.snapshot(provider).unwrap().phase, Phase::Ended);
    match generation.grant_existing(provider) {
        Err(Error::NotReady) => {}
        other => panic!("a retained ended id must be NotReady, got {other:?}"),
    }
    let next = drive_configure(
        &mut generation,
        config(
            &[],
            &["keeper"],
            vec![candidate("keeper", "pkg.hub", &[])],
            &[],
        ),
    )
    .unwrap()
    .instance("keeper")
    .unwrap();
    assert_ne!(next, provider);
    match generation.assemble(
        AssemblyRequest::new(["next-leaf"])
            .allow_start(
                spec("next-leaf", caller_artifact).bind("dep", BindingTarget::Existing(next)),
            )
            .allow_existing(next),
    ) {
        Err(AssemblyError::Kernel(error)) => assert_denied(
            &error,
            "existing instance reuse",
            Some(format!("{next:?}")).as_deref(),
        ),
        other => panic!("a new same-name incarnation must not inherit the grant, got {other:?}"),
    }
    match generation.activate(vec![
        spec("next-leaf", caller_artifact).bind("dep", BindingTarget::Existing(next)),
    ]) {
        Err(error) => assert_denied(
            &error,
            "existing instance reuse",
            Some(format!("{next:?}")).as_deref(),
        ),
        other => panic!("activate must also reject the uninherited incarnation, got {other:?}"),
    }
    let mut stranger = kernel_with(BehaviorPolicy::default());
    let stranger_leaf = stranger
        .install(consumer_manifest("leaf", false), &component("forward"))
        .unwrap();
    match stranger.activate(vec![
        spec("orphan", stranger_leaf).bind("dep", BindingTarget::Existing(keeper)),
    ]) {
        Err(error) => assert_denied(
            &error,
            "existing instance reuse",
            Some(format!("{keeper:?}")).as_deref(),
        ),
        other => panic!("policy must reject a foreign id before generation checks, got {other:?}"),
    }

    let mut opened = kernel_with(loading_policy().allow_existing_instances());
    opened.register(&caller_dir).unwrap();
    let kept = drive_configure(
        &mut opened,
        config(
            &[provider_dir, caller_dir],
            &["keeper"],
            vec![candidate("keeper", "pkg.hub", &[])],
            &[],
        ),
    )
    .unwrap();
    let provider = kept.instance("keeper").unwrap();
    let operation = opened
        .configure(config(
            &[],
            &["leaf"],
            vec![candidate("leaf", "pkg.leaf", &[("dep", "keeper")])],
            &["keeper"],
        ))
        .unwrap();
    assert!(
        format!("{operation:?}").contains("queued"),
        "existing reuse still must not run before drive: {operation:?}"
    );
    let enabled = block_on(wait(&mut opened, operation)).unwrap();
    let leaf = enabled.instance("leaf").unwrap();
    assert_eq!(enabled.reused(), &[provider]);
    assert_forwarded(&mut opened, leaf, provider, b"reused", 1);
    let stopped = block_on(opened.stop_batch(&enabled));
    assert!(stopped.is_success(), "{stopped:?}");
    assert_eq!(
        stopped
            .results
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        vec!["leaf"]
    );
    assert_eq!(opened.snapshot(provider).unwrap().phase, Phase::Running);
    assert_eq!(opened.snapshot(leaf).unwrap().phase, Phase::Ended);
    assert_eq!(
        call(&mut opened, provider, "log", b"").unwrap(),
        b"reused\nA\n"
    );
    assert_eq!(
        call(&mut opened, provider, "count", b"").unwrap(),
        2u32.to_le_bytes()
    );
    stop(&mut opened, provider).unwrap();
    assert_eq!(opened.snapshot(provider).unwrap().phase, Phase::Ended);
}

#[test]
fn evicted_grant_is_unknown_and_the_next_incarnation_is_not_covered() {
    let mut host = Kernel::with_policy(
        Limits {
            max_history: 0,
            ..Limits::default()
        },
        BehaviorPolicy::default(),
    )
    .expect("history eviction kernel");
    let artifact = host
        .install(provider_manifest("hub"), &component(""))
        .unwrap();
    let leaf = host
        .install(consumer_manifest("leaf", false), &component("forward"))
        .unwrap();
    let old = activate(&mut host, vec![spec("keeper", artifact)]).unwrap()[0];
    host.grant_existing(old).expect("running id");
    stop(&mut host, old).unwrap();
    match host.snapshot(old) {
        Err(Error::UnknownInstance) => {}
        other => panic!("max_history 0 must evict the ended id, got {other:?}"),
    }
    match host.grant_existing(old) {
        Err(Error::UnknownInstance) => {}
        other => panic!("an evicted id cannot be granted, got {other:?}"),
    }
    let next = activate(&mut host, vec![spec("keeper", artifact)]).unwrap()[0];
    assert_ne!(next, old);
    assert_eq!(host.snapshot(next).unwrap().phase, Phase::Running);
    match host.assemble(
        AssemblyRequest::new(["leaf"])
            .allow_start(spec("leaf", leaf).bind("dep", BindingTarget::Existing(next)))
            .allow_existing(next),
    ) {
        Err(AssemblyError::Kernel(error)) => assert_denied(
            &error,
            "existing instance reuse",
            Some(format!("{next:?}")).as_deref(),
        ),
        other => panic!("eviction must not transfer the old grant by name, got {other:?}"),
    }
    match host.activate(vec![
        spec("leaf", leaf).bind("dep", BindingTarget::Existing(next)),
    ]) {
        Err(error) => assert_denied(
            &error,
            "existing instance reuse",
            Some(format!("{next:?}")).as_deref(),
        ),
        other => panic!("activate must reject the uninherited incarnation, got {other:?}"),
    }
}

#[test]
fn configure_rejects_incompatible_limits_before_package_registration() {
    let root = scratch("incompatible-limits");
    let kept = root.join("kept");
    let missing = root.join("not-created");
    write_package(&kept, &provider_toml("pkg.kept"), &component(""));
    let mut host = kernel_with(loading_policy());
    let original = host.register(&kept).unwrap();
    let mut requested = config(std::slice::from_ref(&missing), &["ghost"], vec![], &[]);
    requested.limits.max_instances = Some(2);
    match host.configure(requested) {
        Err(ManagementError::RequiresNewKernel) => {}
        other => panic!("limit mismatch must fail before package IO, got {other:?}"),
    }
    assert!(!missing.exists());
    assert_eq!(host.packages().len(), 1);
    assert_eq!(host.packages()[0].artifact(), original.artifact());
    assert_eq!(host.limits(), &Limits::default());
    assert!(host.instances().is_empty());

    let enabled = drive_configure(
        &mut host,
        config(
            &[kept],
            &["kept"],
            vec![candidate("kept", "pkg.kept", &[])],
            &[],
        ),
    )
    .unwrap();
    assert_eq!(
        call(
            &mut host,
            enabled.instance("kept").unwrap(),
            "record",
            b"still-there"
        )
        .unwrap(),
        b"provider:1:still-there"
    );
}

#[test]
fn explicit_registered_snapshot_survives_but_unverified_index_reuse_is_rejected() {
    let dir = scratch("snapshot-reuse").join("pkg");
    write_package(&dir, &provider_toml("pkg.snap"), &component(""));
    let mut host = kernel_with(loading_policy());
    let original = host.register(&dir).unwrap();
    fs::write(dir.join("plugin.wasm"), b"replaced-with-garbage").unwrap();
    let error = host.configure(config(
        std::slice::from_ref(&dir),
        &["indexed"],
        vec![candidate("indexed", "pkg.snap", &[])],
        &[],
    )).unwrap_err();
    let ManagementError::PackageLoadingFailed(report) = error else {
        panic!("an unverified registration must not bypass indexed content validation");
    };
    assert!(report.registered.is_empty());
    assert!(report.reused.is_empty());
    assert_eq!(report.failures.len(), 1);
    assert!(matches!(
        &report.failures[0].error,
        ManagementError::Collection(ostler::CollectionError::DigestMismatch(path))
            if *path == dir.join("plugin.wasm")
    ));
    assert!(host.instances().is_empty());

    let enabled = drive_configure(
        &mut host,
        config(
            &[],
            &["snap"],
            vec![candidate("snap", "pkg.snap", &[])],
            &[],
        ),
    )
    .unwrap();
    let id = enabled.instance("snap").unwrap();
    assert_eq!(host.packages().len(), 1);
    assert_eq!(host.packages()[0].artifact(), original.artifact());
    assert_eq!(
        call(&mut host, id, "record", b"snapshot").unwrap(),
        b"provider:1:snapshot"
    );
    match host.register(&dir) {
        Err(ManagementError::DuplicatePackage(package)) => {
            assert_eq!(package.id, "pkg.snap");
            assert_eq!(package.version, Version::new(1, 0, 0));
        }
        other => panic!("independent register must still reject the identity, got {other:?}"),
    }
    assert_eq!(
        call(&mut host, id, "count", b"").unwrap(),
        1u32.to_le_bytes()
    );

    fs::write(dir.join("plugin.toml"), b"not toml {{{").unwrap();
    let operation = host
        .configure(config(&[dir], &[], vec![], &[]))
        .unwrap_or_else(|error| panic!("empty roots must not read deployment files: {error}"));
    assert!(
        format!("{operation:?}").contains("finished"),
        "{operation:?}"
    );
    let receipt = block_on(operation.wait()).unwrap();
    assert!(receipt.instances().is_empty());
    assert_eq!(host.packages()[0].manifest().version, Version::new(1, 0, 0));
    assert_eq!(
        call(&mut host, id, "record", b"still-snapshot").unwrap(),
        b"provider:2:still-snapshot"
    );
}

#[test]
fn empty_roots_skip_indexes_and_return_a_completed_empty_receipt() {
    let dir = scratch("empty-roots").join("failing");
    write_package(&dir, &provider_toml("pkg.fail"), &component("init-fail"));
    fs::remove_file(dir.join("collection.toml")).unwrap();
    let (mut kernel, operation) = Kernel::builder()
        .policy(loading_policy())
        .config(config(std::slice::from_ref(&dir), &[], vec![], &[]))
        .prepare()
        .unwrap();
    assert!(
        format!("{operation:?}").contains("finished"),
        "empty roots must already be complete, not waiting for a poll: {operation:?}"
    );
    assert!(kernel.packages().is_empty(), "empty roots must not compile packages");
    assert!(kernel.instances().is_empty());
    let receipt = block_on(operation.wait()).unwrap();
    assert!(receipt.instances().is_empty());
    assert!(receipt.reused().is_empty());
    assert!(
        kernel.instances().is_empty(),
        "a completed empty receipt must not have run init-fail"
    );
    let preloaded = kernel.load_packages([&dir]);
    assert!(preloaded.is_success(), "{preloaded:?}");
    assert_eq!(preloaded.registered.len(), 1);
    assert!(kernel.instances().is_empty(), "explicit preloading must not run init");

    let again = kernel.configure(config(&[], &[], vec![], &[])).unwrap();
    assert!(format!("{again:?}").contains("finished"), "{again:?}");
    let second = block_on(again.wait()).unwrap();
    assert!(second.instances().is_empty());
    assert_eq!(kernel.packages().len(), 1);
    assert!(kernel.instances().is_empty());
}

#[test]
fn failed_prepare_drops_the_kernel_and_reported_ids_are_unusable() {
    let root = scratch("dropped-prepare");
    let good = root.join("good");
    let bad = root.join("bad");
    write_package(&good, &provider_toml("pkg.good"), &component(""));
    write_package(&bad, &provider_toml("pkg.bad"), &wat::parse_str("(component)").unwrap());
    let prepared = Kernel::builder()
        .policy(loading_policy())
        .config(config(
            &[good, bad.clone()],
            &["good", "bad"],
            vec![candidate("good", "pkg.good", &[]), candidate("bad", "pkg.bad", &[])],
            &[],
        ))
        .prepare();
    let ManagementError::PackageLoadingFailed(report) = prepared.unwrap_err() else {
        panic!("partial load must fail preparation");
    };
    assert_eq!(report.registered.len(), 1);
    assert_eq!(report.registered[0].identity().id, "pkg.good");
    assert_eq!(report.failures.len(), 1);
    assert_eq!(report.failures[0].directory, bad);
    assert!(matches!(
        report.failures[0].error,
        ManagementError::Kernel(Error::ComponentAbiMismatch(_))
    ));
    let orphan = report.registered[0].artifact();

    let mut other = Kernel::new(Limits::default()).unwrap();
    let operation = other.activate(vec![spec("orphan", orphan)]).unwrap();
    assert!(other.instances().is_empty());
    match block_on(wait(&mut other, operation)) {
        Err(Error::UnknownArtifact) => {}
        other => panic!("ids from a dropped prepare kernel must not activate, got {other:?}"),
    }
    assert!(other.instances().is_empty());
    assert!(other.packages().is_empty());
}

#[test]
fn configuration_operation_outlives_the_observer_and_cancel_keeps_the_package() {
    let owned = scratch("op-ownership").join("provider");
    write_package(&owned, &provider_toml("pkg.own"), &component(""));
    let (mut kernel, operation) = Kernel::builder()
        .policy(loading_policy())
        .config(config(
            &[owned],
            &["own"],
            vec![candidate("own", "pkg.own", &[])],
            &[],
        ))
        .prepare()
        .unwrap();
    drop(operation);
    assert!(
        kernel.instances().is_empty(),
        "startup stays queued until drive"
    );
    assert_eq!(kernel.packages().len(), 1);
    block_on(kernel.drive());
    let running = kernel
        .instances()
        .into_iter()
        .find(|item| item.name == "own" && item.phase == Phase::Running)
        .expect("dropping the observer must not cancel the submitted provider");
    assert_eq!(
        call(&mut kernel, running.id, "record", b"owned").unwrap(),
        b"provider:1:owned"
    );
    assert_eq!(
        call(&mut kernel, running.id, "count", b"").unwrap(),
        1u32.to_le_bytes()
    );
    stop(&mut kernel, running.id).unwrap();
    assert_eq!(kernel.snapshot(running.id).unwrap().phase, Phase::Ended);

    let cancelled_dir = scratch("op-cancel").join("pkg");
    write_package(&cancelled_dir, &provider_toml("pkg.cancel"), &component(""));
    let mut cancelled = kernel_with(loading_policy());
    let operation = cancelled
        .configure(config(
            std::slice::from_ref(&cancelled_dir),
            &["gone"],
            vec![candidate("gone", "pkg.cancel", &[])],
            &[],
        ))
        .unwrap();
    assert!(cancelled.instances().is_empty());
    assert_eq!(cancelled.packages().len(), 1);
    assert_eq!(operation.cancel(), ostler::CancelResult::QueuedCancelled);
    block_on(cancelled.drive());
    match block_on(operation.wait()) {
        Err(Error::Cancelled) => {}
        other => panic!("queued cancel must finish as Cancelled after drive, got {other:?}"),
    }
    assert!(cancelled.instances().is_empty());
    assert_eq!(cancelled.packages().len(), 1);
    assert_eq!(cancelled.packages()[0].identity().id, "pkg.cancel");
    assert!(cancelled_dir.join("plugin.wasm").is_file());
    assert!(cancelled_dir.join("plugin.toml").is_file());
}

#[test]
fn conflicting_sources_reject_behavior_fields_and_omitted_limits_stay() {
    let missing = scratch("source-conflict").join("absent.toml");
    assert!(!missing.exists());
    match Kernel::builder()
        .config(RuntimeConfig::default())
        .config_file(&missing)
        .prepare()
    {
        Err(ManagementError::InvalidConfig(message)) => {
            assert_eq!(
                message,
                "provide one configuration source, not multiple sources"
            );
        }
        other => panic!("conflicting sources must not fall back to a read or value: {other:?}"),
    }
    assert!(!missing.exists());

    match RuntimeConfig::parse("allow_dependency_start = true\n") {
        Err(error @ ManagementError::ConfigSyntax(_)) => {
            let rendered = error.to_string();
            assert!(
                rendered.contains("allow_dependency_start"),
                "program behavior is not configuration data: {rendered}"
            );
        }
        other => panic!("unknown behavior field must be ConfigSyntax, got {other:?}"),
    }

    let custom = Limits {
        fuel: 2_000_000,
        max_instances: 3,
        call_timeout: Duration::new(0, 750_000),
        ..Limits::default()
    };
    let mut host = Kernel::with_policy(custom.clone(), loading_policy()).unwrap();
    let operation = host
        .configure(RuntimeConfig::default())
        .unwrap_or_else(|error| panic!("omitted limits must not require a new kernel: {error}"));
    assert!(
        format!("{operation:?}").contains("finished"),
        "default document must already be a completed empty receipt: {operation:?}"
    );
    let receipt = block_on(operation.wait()).unwrap();
    assert!(receipt.instances().is_empty());
    assert!(receipt.reused().is_empty());
    assert_eq!(host.limits(), &custom);
    assert_eq!(host.limits().call_timeout, Duration::new(0, 750_000));
    assert!(host.instances().is_empty());
    assert!(host.packages().is_empty());
}

#[test]
fn existing_kernel_partial_load_keeps_good_artifact_then_starts_it() {
    let root = scratch("partial-existing");
    let good = root.join("good");
    let bad = root.join("bad");
    write_package(&good, &provider_toml("pkg.good"), &component(""));
    write_package(&bad, &provider_toml("pkg.bad"), &wat::parse_str("(component)").unwrap());
    let custom = Limits {
        fuel: 250_000,
        max_instances: 5,
        call_timeout: Duration::new(5, 400_000),
        ..Limits::default()
    };
    let mut host = Kernel::with_policy(custom.clone(), loading_policy()).unwrap();
    let kept = match host.configure(config(
        &[good.clone(), bad.clone()],
        &["good", "bad"],
        vec![candidate("good", "pkg.good", &[]), candidate("bad", "pkg.bad", &[])],
        &[],
    )) {
        Err(ManagementError::PackageLoadingFailed(report)) => {
            assert_eq!(report.registered.len(), 1);
            assert_eq!(report.failures.len(), 1);
            assert_eq!(report.registered[0].identity().id, "pkg.good");
            assert_eq!(report.failures[0].directory, bad);
            assert!(matches!(
                report.failures[0].error,
                ManagementError::Kernel(Error::ComponentAbiMismatch(_))
            ));
            report.registered[0].artifact()
        }
        other => panic!("existing kernel must keep a partial load report, got {other:?}"),
    };
    assert_eq!(host.packages().len(), 1);
    assert_eq!(host.packages()[0].artifact(), kept);
    assert_eq!(host.packages()[0].identity().id, "pkg.good");
    assert!(host.instances().is_empty());
    assert_eq!(host.limits(), &custom);

    let enabled = drive_configure(
        &mut host,
        config(
            &[good],
            &["kept"],
            vec![candidate("kept", "pkg.good", &[])],
            &[],
        ),
    )
    .unwrap();
    assert_eq!(host.packages().len(), 1);
    assert_eq!(host.packages()[0].artifact(), kept);
    let id = enabled.instance("kept").unwrap();
    assert_eq!(
        call(&mut host, id, "record", b"partial").unwrap(),
        b"provider:1:partial"
    );
    assert_eq!(
        call(&mut host, id, "count", b"").unwrap(),
        1u32.to_le_bytes()
    );
    stop(&mut host, id).unwrap();
    assert_eq!(host.snapshot(id).unwrap().phase, Phase::Ended);
}

#[test]
fn collection_and_selected_package_directories_require_separate_exact_grants() {
    let root = scratch("collection-grants");
    let package = root.join("child");
    write_package(&package, &provider_toml("pkg.child"), &component(""));
    let index = root.join("collection.toml");
    fs::write(
        &index,
        ostler::build_collection_index(
            &root, [PathBuf::from("child")], &ostler::CollectionLimits::default(),
        ).unwrap(),
    ).unwrap();
    let requested = RuntimeConfig {
        collections: vec![index.clone()],
        roots: vec!["child".into()],
        instances: vec![candidate("child", "pkg.child", &[])],
        ..RuntimeConfig::default()
    };
    let collection = ostler::PluginCollection::read(
        &index, &ostler::CollectionLimits::default(),
    ).unwrap();
    let mut child_only = kernel_with(BehaviorPolicy::default().allow_package_directory(&package));
    for error in [
        child_only.configure(requested.clone()).unwrap_err(),
        requested.assembly_request(&child_only, std::slice::from_ref(&collection)).unwrap_err(),
    ] {
        let ManagementError::Kernel(error) = error else {
            panic!("index directory authorization must precede index IO");
        };
        assert_denied(&error, "package directory loading", Some(root.to_str().unwrap()));
    }
    assert!(child_only.packages().is_empty());
    let mut parent_only = kernel_with(BehaviorPolicy::default().allow_package_directory(&root));
    let error = parent_only.configure(requested.clone()).unwrap_err();
    let ManagementError::Assembly(AssemblyError::Kernel(error)) = error else {
        panic!("an index-directory grant must not authorize its selected child");
    };
    assert_denied(&error, "package directory loading", Some(package.to_str().unwrap()));
    assert!(parent_only.packages().is_empty());
    assert!(parent_only.instances().is_empty());
    let request = requested.assembly_request(&parent_only, &[collection]).unwrap();
    match parent_only.assemble(request) {
        Err(AssemblyError::Kernel(error)) => assert_denied(
            &error, "package directory loading", Some(package.to_str().unwrap()),
        ),
        other => panic!("passing a host-read snapshot must not bypass child authorization: {other:?}"),
    }
    let mut allowed = kernel_with(
        BehaviorPolicy::default()
            .allow_package_directory(&root)
            .allow_package_directory(&package),
    );
    let receipt = drive_configure(&mut allowed, requested).unwrap();
    let id = receipt.instance("child").unwrap();
    assert_eq!(call(&mut allowed, id, "record", b"exact").unwrap(), b"provider:1:exact");
}
