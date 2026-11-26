mod support;

use std::{
    fs,
    path::{Path, PathBuf},
    task::Context,
};

use futures::executor::block_on;
use ostler::{
    AssemblyError, AssemblyPlan, AssemblyRequest, BindingTarget, CancelResult, EnabledPlugins,
    Error, FaultKind, InstanceId, InstanceSpec, Kernel, Limits, ManagementError, PackageId, Phase,
    RuntimeConfig, RuntimeInstance, StopReport, Termination,
};
use semver::Version;
use support::{activate, call, component, consumer_manifest, provider_manifest, stop};

fn scratch(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("management-tests")
        .join(name);
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).expect("create scratch directory");
    path
}

fn write_package(dir: &Path, manifest: &str, wasm: &[u8]) {
    support::write_package(dir, manifest, wasm);
}

fn provider_toml(id: &str, version: &str) -> String {
    let mut manifest = provider_manifest(id);
    manifest.version = Version::parse(version).expect("version");
    toml::to_string(&manifest).expect("serialize manifest")
}

fn consumer_toml(id: &str, version: &str) -> String {
    let mut manifest = consumer_manifest(id, false);
    manifest.version = Version::parse(version).expect("version");
    toml::to_string(&manifest).expect("serialize manifest")
}

fn other_toml(id: &str) -> String {
    let mut manifest = provider_manifest(id);
    let provided = manifest.provides.remove("echo").expect("echo capability");
    manifest.provides.insert("other".into(), provided);
    toml::to_string(&manifest).expect("serialize manifest")
}

fn new_kernel() -> Kernel {
    Kernel::new(Limits::default()).expect("kernel")
}

/// Test-only adapter. Product enable/assemble never accept RuntimeConfig.
fn request(kernel: &Kernel, config: &RuntimeConfig) -> Result<AssemblyRequest, ManagementError> {
    config.assembly_request(kernel, &[])
}

fn plan_from_config(
    kernel: &Kernel, config: &RuntimeConfig,
) -> Result<AssemblyPlan, ManagementError> {
    Ok(kernel.assemble(request(kernel, config)?)?)
}

fn candidate(name: &str, id: &str, version: &str, bindings: &[(&str, &str)]) -> RuntimeInstance {
    RuntimeInstance {
        name: name.into(),
        package: PackageId {
            id: id.into(),
            version: Version::parse(version).expect("version"),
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

fn enable(kernel: &mut Kernel, config: &RuntimeConfig) -> Result<EnabledPlugins, ManagementError> {
    let request = request(kernel, config)?;
    block_on(kernel.enable(request))
}

fn stop_batch(kernel: &mut Kernel, enabled: &EnabledPlugins) -> StopReport {
    block_on(kernel.stop_batch(enabled))
}

fn expect_err<T: std::fmt::Debug>(result: Result<T, ManagementError>) -> ManagementError {
    match result {
        Ok(value) => panic!("expected management error, got {value:?}"),
        Err(error) => error,
    }
}

fn phase_named(kernel: &Kernel, name: &str) -> Option<Phase> {
    kernel
        .instances()
        .into_iter()
        .find(|snapshot| snapshot.name == name)
        .map(|snapshot| snapshot.phase)
}

fn running(kernel: &Kernel, name: &str) -> InstanceId {
    let snapshot = kernel
        .instances()
        .into_iter()
        .find(|snapshot| snapshot.name == name)
        .unwrap_or_else(|| panic!("missing instance {name}"));
    assert_eq!(snapshot.phase, Phase::Running, "{name}");
    snapshot.id
}

#[test]
fn arbitrary_names_and_forward_record_prove_a_real_cross_plugin_call() {
    let root = scratch("cross-call");
    let provider_dir = root.join("unrelated-shelf");
    let consumer_dir = root.join("other-shelf");
    fs::create_dir_all(&provider_dir).unwrap();
    fs::write(
        provider_dir.join("plugin.toml"),
        provider_toml("lab.recorder", "1.2.3"),
    )
    .unwrap();
    fs::write(provider_dir.join("plugin.wasm"), component("")).unwrap();
    fs::write(provider_dir.join("README"), b"ignored").unwrap();
    fs::write(
        provider_dir.join("plugin.component.wasm"),
        b"not the component",
    )
    .unwrap();
    write_package(
        &consumer_dir,
        &consumer_toml("lab.forwarder", "9.9.9"),
        &component("forward"),
    );
    fs::write(consumer_dir.join("notes.txt"), b"also ignored").unwrap();

    let mut host = new_kernel();
    let provider = host.register(&provider_dir).unwrap();
    let consumer = host.register(&consumer_dir).unwrap();
    assert_eq!(provider.directory(), provider_dir.as_path());
    assert_eq!(provider.identity().id, "lab.recorder");
    assert_eq!(provider.identity().version, Version::new(1, 2, 3));
    assert_eq!(consumer.manifest().id, "lab.forwarder");
    assert_ne!(provider.artifact(), consumer.artifact());
    assert!(host.instances().is_empty());

    let cfg = config(
        &[provider_dir, consumer_dir],
        &["caller-beta"],
        vec![
            candidate("counter-alpha", "lab.recorder", "1.2.3", &[]),
            candidate(
                "caller-beta",
                "lab.forwarder",
                "9.9.9",
                &[("dep", "counter-alpha")],
            ),
        ],
        &[],
    );
    let enabled = enable(&mut host, &cfg).unwrap();
    let caller = enabled.instance("caller-beta").unwrap();
    let counter = enabled.instance("counter-alpha").unwrap();
    assert!(enabled.reused().is_empty());
    let response = call(&mut host, caller, "record", b"from-caller").unwrap();
    assert_eq!(response, b"provider:1:from-caller");
    assert_ne!(response, b"from-caller");
    assert_eq!(
        call(&mut host, counter, "log", b"").unwrap(),
        b"from-caller\n"
    );
    assert_eq!(
        call(&mut host, counter, "count", b"").unwrap(),
        1u32.to_le_bytes()
    );
    assert_eq!(
        call(&mut host, caller, "record", b"again").unwrap(),
        b"provider:2:again"
    );
    assert_eq!(
        call(&mut host, counter, "count", b"").unwrap(),
        2u32.to_le_bytes()
    );
}

#[cfg(unix)]
#[test]
fn symlink_to_a_regular_component_is_followed_and_a_socket_is_rejected() {
    let root = scratch("unix-special");
    let linked = root.join("linked");
    fs::create_dir_all(&linked).unwrap();
    fs::write(
        linked.join("plugin.toml"),
        provider_toml("pkg.link", "1.0.0"),
    )
    .unwrap();
    let payload = linked.join("payload.wasm");
    fs::write(&payload, component("")).unwrap();
    std::os::unix::fs::symlink(&payload, linked.join("plugin.wasm")).unwrap();
    let mut host = new_kernel();
    let info = host.register(&linked).unwrap();
    assert_eq!(info.identity().id, "pkg.link");
    assert_eq!(info.identity().version, Version::new(1, 0, 0));
    let enabled = enable(
        &mut host,
        &config(
            &[],
            &["link"],
            vec![candidate("link", "pkg.link", "1.0.0", &[])],
            &[],
        ),
    )
    .unwrap();
    assert_eq!(
        call(
            &mut host,
            enabled.instance("link").unwrap(),
            "record",
            b"via-link"
        )
        .unwrap(),
        b"provider:1:via-link"
    );

    let socket_dir = root.join("socket");
    fs::create_dir_all(&socket_dir).unwrap();
    fs::write(
        socket_dir.join("plugin.toml"),
        provider_toml("pkg.sock", "1.0.0"),
    )
    .unwrap();
    let socket = socket_dir.join("plugin.wasm");
    let _listener = std::os::unix::net::UnixListener::bind(&socket).expect("bind unix socket");
    match expect_err(host.register(&socket_dir)) {
        ManagementError::NotRegularFile(path) => assert_eq!(path, socket),
        other => panic!("{other:?}"),
    }
    assert_eq!(host.packages().len(), 1);
}

#[test]
fn register_and_plan_do_not_start_init_fail_or_trap_guests() {
    let root = scratch("static-register");
    let fail_dir = root.join("fail-pack");
    let trap_dir = root.join("trap-pack");
    write_package(
        &fail_dir,
        &provider_toml("pkg.fail", "1.0.0"),
        &component("init-fail"),
    );
    write_package(
        &trap_dir,
        &provider_toml("pkg.trap", "1.0.0"),
        &component("init-trap"),
    );
    let mut host = new_kernel();
    host.register(&fail_dir).unwrap();
    host.register(&trap_dir).unwrap();
    assert_eq!(host.packages().len(), 2);
    assert!(host.instances().is_empty());

    let fail_cfg = config(
        std::slice::from_ref(&fail_dir),
        &["will-fail"],
        vec![candidate("will-fail", "pkg.fail", "1.0.0", &[])],
        &[],
    );
    let plan = plan_from_config(&host, &fail_cfg).unwrap();
    assert_eq!(plan.starts().len(), 1);
    assert_eq!(plan.starts()[0].name, "will-fail");
    assert!(host.instances().is_empty());
    {
        let pending = host.enable(request(&host, &fail_cfg).unwrap());
        drop(pending);
    }
    assert!(
        host.instances().is_empty(),
        "an unpolled enable future must not instantiate"
    );

    let failed = expect_err(enable(&mut host, &fail_cfg));
    match failed {
        ManagementError::Kernel(Error::ActivationFailed { cause, cleanup, .. }) => {
            assert!(cleanup.is_empty(), "{cleanup:?}");
            assert_eq!(*cause, Error::Application(b"init failed".to_vec()));
        }
        other => panic!("expected init failure, got {other:?}"),
    }
    assert!(
        host.instances()
            .iter()
            .all(|item| item.phase != Phase::Running)
    );
    assert_eq!(phase_named(&host, "will-fail"), Some(Phase::Ended));

    let trap_cfg = config(
        &[trap_dir],
        &["will-trap"],
        vec![candidate("will-trap", "pkg.trap", "1.0.0", &[])],
        &[],
    );
    let trapped = expect_err(enable(&mut host, &trap_cfg));
    match trapped {
        ManagementError::Kernel(Error::ActivationFailed { cause, cleanup, .. }) => {
            assert!(cleanup.is_empty(), "{cleanup:?}");
            assert!(matches!(
                cause.as_ref(),
                Error::Fault {
                    kind: FaultKind::Trap,
                    ..
                }
            ));
        }
        other => panic!("expected init trap, got {other:?}"),
    }
    let trap = host
        .instances()
        .into_iter()
        .find(|item| item.name == "will-trap")
        .unwrap();
    assert_eq!(trap.phase, Phase::Ended);
    assert_eq!(trap.termination, Some(Termination::Faulted));
    assert!(
        host.instances()
            .iter()
            .all(|item| item.phase != Phase::Running)
    );
}

#[test]
fn duplicate_identity_is_rejected_and_versions_do_not_select_latest() {
    let root = scratch("versions");
    let first = root.join("copy-a");
    let duplicate = root.join("copy-b");
    let newer = root.join("copy-v2");
    write_package(&first, &provider_toml("pkg.same", "1.0.0"), &component(""));
    write_package(
        &duplicate,
        &provider_toml("pkg.same", "1.0.0"),
        b"not a component",
    );
    write_package(
        &newer,
        &provider_toml("pkg.same", "2.0.0"),
        &component("init-fail"),
    );
    let mut host = new_kernel();
    let original = host.register(&first).unwrap();
    let duplicate_error = expect_err(host.register(&duplicate));
    match duplicate_error {
        ManagementError::DuplicatePackage(package) => {
            assert_eq!(package.id, "pkg.same");
            assert_eq!(package.version, Version::new(1, 0, 0));
        }
        other => panic!("expected duplicate, got {other:?}"),
    }
    let second = host.register(&newer).unwrap();
    assert_ne!(original.artifact(), second.artifact());
    let listed = host.packages();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].artifact(), original.artifact());
    assert_eq!(listed[0].manifest().version, Version::new(1, 0, 0));

    let ambiguous = config(
        &[],
        &["caller"],
        vec![
            candidate("caller", "pkg.caller", "1.0.0", &[]),
            candidate("older", "pkg.same", "1.0.0", &[]),
            candidate("newer", "pkg.same", "2.0.0", &[]),
        ],
        &[],
    );
    write_package(
        &root.join("caller"),
        &consumer_toml("pkg.caller", "1.0.0"),
        &component("forward"),
    );
    host.register(root.join("caller")).unwrap();
    match expect_err(plan_from_config(&host, &ambiguous)) {
        ManagementError::Assembly(AssemblyError::AmbiguousProviders(ambiguities)) => {
            let [question] = ambiguities.as_slice() else {
                panic!("expected one provider choice, got {ambiguities:?}");
            };
            assert_eq!(question.instance, "caller");
            let names: Vec<_> = question.candidates().iter().map(|item| item.name.as_str()).collect();
            assert_eq!(names, ["newer", "older"]);
        }
        other => panic!("expected ambiguity, got {other:?}"),
    }
    assert!(host.instances().is_empty());

    let pinned = config(
        &[],
        &["caller"],
        vec![
            candidate("caller", "pkg.caller", "1.0.0", &[("dep", "older")]),
            candidate("older", "pkg.same", "1.0.0", &[]),
            candidate("newer", "pkg.same", "2.0.0", &[]),
        ],
        &[],
    );
    let plan = plan_from_config(&host, &pinned).unwrap();
    assert!(matches!(
        &plan.starts()
            .iter()
            .find(|spec| spec.name == "older")
            .unwrap()
            .source,
        ostler::PluginSource::Artifact(artifact) if *artifact == original.artifact()
    ));
    assert!(plan.starts().iter().all(|spec| spec.name != "newer"));
    let enabled = enable(&mut host, &pinned).unwrap();
    assert!(enabled.instance("newer").is_none());
    assert_eq!(phase_named(&host, "newer"), None);
    let response = call(
        &mut host,
        enabled.instance("caller").unwrap(),
        "record",
        b"pinned",
    )
    .unwrap();
    assert_eq!(response, b"provider:1:pinned");
}

#[test]
fn load_packages_keeps_partial_success_without_a_config_precondition() {
    // The old batch entry rejected an enable document before touching paths.
    // Shape and empty-root refusal now belong only to parse / assembly_request.
    // Directory registration does not borrow that precondition.
    let root = scratch("partial-load");
    let good = root.join("good");
    let bad = root.join("bad");
    let missing = root.join("missing");
    write_package(&good, &provider_toml("pkg.good", "1.0.0"), &component(""));
    write_package(&bad, &provider_toml("pkg.bad", "1.0.0"), b"broken");
    let incompatible = root.join("incompatible");
    write_package(
        &incompatible,
        &provider_toml("pkg.incompatible", "1.0.0"),
        &wat::parse_str("(component)").unwrap(),
    );
    let duplicate_roots = RuntimeConfig::parse("roots = [\"solo\", \"solo\"]\n").unwrap_err();
    assert!(matches!(duplicate_roots, ManagementError::InvalidConfig(_)));
    let empty_roots = RuntimeConfig::parse(
        "collections = [\"good/collection.toml\"]\n[[instances]]\nname = \"solo\"\npackage = { id = \"pkg.good\", version = \"1.0.0\" }\n",
    )
    .unwrap();
    assert!(empty_roots.roots.is_empty());
    let mut host = new_kernel();
    match expect_err(empty_roots.assembly_request(&host, &[])) {
        ManagementError::Assembly(AssemblyError::EmptyRoots) => {}
        other => panic!("expected empty roots, got {other:?}"),
    }
    assert!(
        host.packages().is_empty(),
        "request conversion must not register document paths"
    );

    let report = host.load_packages([&good, &missing, &bad, &incompatible]);
    assert!(!report.is_success());
    assert_eq!(report.registered.len(), 1);
    assert_eq!(report.registered[0].identity().id, "pkg.good");
    assert_eq!(report.failures.len(), 3);
    assert_eq!(report.failures[0].directory, missing);
    assert!(matches!(
        report.failures[0].error,
        ManagementError::Io { .. }
    ));
    assert_eq!(report.failures[1].directory, bad);
    assert!(matches!(
        report.failures[1].error,
        ManagementError::Kernel(Error::ComponentCompile(_))
    ));
    assert_eq!(report.failures[2].directory, incompatible);
    assert!(matches!(
        report.failures[2].error,
        ManagementError::Kernel(Error::ComponentAbiMismatch(_))
    ));
    assert_eq!(host.packages().len(), 1);

    let again = host.load_packages(std::slice::from_ref(&good));
    assert_eq!(again.registered.len(), 0);
    assert!(matches!(
        &again.failures[0].error,
        ManagementError::DuplicatePackage(package) if package.id == "pkg.good"
    ));
    assert_eq!(host.packages().len(), 1);

    let enabled = enable(
        &mut host,
        &config(
            &[],
            &["solo"],
            vec![candidate("solo", "pkg.good", "1.0.0", &[])],
            &[],
        ),
    )
    .unwrap();
    assert_eq!(
        call(
            &mut host,
            enabled.instance("solo").unwrap(),
            "record",
            b"kept"
        )
        .unwrap(),
        b"provider:1:kept"
    );
}

#[test]
fn package_io_rejects_wrong_names_non_files_encoding_size_and_abi() {
    let root = scratch("package-io");
    let mut host = new_kernel();

    let wrong_manifest = root.join("wrong-manifest");
    fs::create_dir_all(&wrong_manifest).unwrap();
    fs::write(
        wrong_manifest.join("manifest.toml"),
        provider_toml("pkg.x", "1.0.0"),
    )
    .unwrap();
    fs::write(wrong_manifest.join("plugin.wasm"), component("")).unwrap();
    match expect_err(host.register(&wrong_manifest)) {
        ManagementError::Io { path, source } => {
            assert_eq!(path, wrong_manifest.join("plugin.toml"));
            assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
        }
        other => panic!("{other:?}"),
    }

    let wrong_wasm = root.join("wrong-wasm");
    fs::create_dir_all(&wrong_wasm).unwrap();
    fs::write(
        wrong_wasm.join("plugin.toml"),
        provider_toml("pkg.x", "1.0.0"),
    )
    .unwrap();
    fs::write(wrong_wasm.join("component.wasm"), component("")).unwrap();
    match expect_err(host.register(&wrong_wasm)) {
        ManagementError::Io { path, source } => {
            assert_eq!(path, wrong_wasm.join("plugin.wasm"));
            assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
        }
        other => panic!("{other:?}"),
    }

    let toml_dir = root.join("toml-dir");
    fs::create_dir_all(toml_dir.join("plugin.toml")).unwrap();
    match expect_err(host.register(&toml_dir)) {
        ManagementError::NotRegularFile(path) => assert_eq!(path, toml_dir.join("plugin.toml")),
        other => panic!("{other:?}"),
    }

    let wasm_dir = root.join("wasm-dir");
    fs::create_dir_all(wasm_dir.join("plugin.wasm")).unwrap();
    fs::write(
        wasm_dir.join("plugin.toml"),
        provider_toml("pkg.x", "1.0.0"),
    )
    .unwrap();
    match expect_err(host.register(&wasm_dir)) {
        ManagementError::NotRegularFile(path) => assert_eq!(path, wasm_dir.join("plugin.wasm")),
        other => panic!("{other:?}"),
    }

    let utf8 = root.join("utf8");
    fs::create_dir_all(&utf8).unwrap();
    fs::write(
        utf8.join("plugin.toml"),
        b"id = \"p\"\nversion = \"1.0.0\"\n\xff",
    )
    .unwrap();
    match expect_err(host.register(&utf8)) {
        ManagementError::Utf8 { path, .. } => assert_eq!(path, utf8.join("plugin.toml")),
        other => panic!("{other:?}"),
    }

    let huge_toml = root.join("huge-toml");
    fs::create_dir_all(&huge_toml).unwrap();
    let mut text = b"id = \"p\"\nversion = \"1.0.0\"\n# ".to_vec();
    text.extend(std::iter::repeat_n(b'x', 70_000));
    fs::write(huge_toml.join("plugin.toml"), &text).unwrap();
    match expect_err(host.register(&huge_toml)) {
        ManagementError::TooLarge {
            path,
            limit,
            actual,
        } => {
            assert_eq!(path, huge_toml.join("plugin.toml"));
            assert_eq!(limit, 64 * 1024);
            assert_eq!(actual, 64 * 1024 + 1);
            assert!(text.len() > actual);
        }
        other => panic!("{other:?}"),
    }

    let missing_version = root.join("missing-version");
    write_package(
        &missing_version,
        "id = \"pkg.x\"\n\n[provides.echo]\nversion = \"1.0.0\"\n",
        &component(""),
    );
    match expect_err(host.register(&missing_version)) {
        ManagementError::Kernel(Error::InvalidManifest(message)) => {
            assert!(
                message.contains("version"),
                "missing version must not be masked by an unrelated field: {message}"
            );
        }
        other => panic!("expected missing version, got {other:?}"),
    }

    let unknown = root.join("unknown-field");
    write_package(
        &unknown,
        "id = \"pkg.x\"\nversion = \"1.0.0\"\nauthor = \"nope\"\n",
        &component(""),
    );
    assert!(matches!(
        expect_err(host.register(&unknown)),
        ManagementError::Kernel(Error::InvalidManifest(_))
    ));

    let garbage = root.join("garbage");
    write_package(
        &garbage,
        &provider_toml("pkg.x", "1.0.0"),
        b"not a wasm component",
    );
    assert!(matches!(
        expect_err(host.register(&garbage)),
        ManagementError::Kernel(Error::ComponentCompile(_))
    ));

    let core = root.join("core-module");
    write_package(
        &core,
        &provider_toml("pkg.x", "1.0.0"),
        &wat::parse_str("(module)").unwrap(),
    );
    assert!(matches!(
        expect_err(host.register(&core)),
        ManagementError::Kernel(Error::ComponentCompile(_))
    ));
    assert!(host.packages().is_empty());
    assert!(host.instances().is_empty());

    let limit = 128;
    let mut limited = Kernel::new(Limits {
        max_component_bytes: limit,
        ..Limits::default()
    })
    .unwrap();
    let oversize = root.join("oversize-wasm");
    fs::create_dir_all(&oversize).unwrap();
    fs::write(
        oversize.join("plugin.toml"),
        provider_toml("pkg.x", "1.0.0"),
    )
    .unwrap();
    let wasm_path = oversize.join("plugin.wasm");
    fs::write(&wasm_path, vec![0u8; limit + 100]).unwrap();
    match expect_err(limited.register(&oversize)) {
        ManagementError::TooLarge {
            path,
            limit: got,
            actual,
        } => {
            assert_eq!(path, wasm_path);
            assert_eq!(got, limit);
            assert_eq!(actual, limit + 1);
            assert!(fs::metadata(&wasm_path).unwrap().len() > actual as u64);
        }
        other => panic!("{other:?}"),
    }
    assert!(limited.packages().is_empty());
}

#[test]
fn runtime_config_is_strict_and_collection_paths_follow_the_file() {
    let exact = {
        let prefix = "roots = [\"solo\"]\n# ";
        let mut text = prefix.to_owned();
        text.push_str(&"a".repeat(64 * 1024 - prefix.len()));
        text
    };
    assert_eq!(exact.len(), 64 * 1024);
    assert!(RuntimeConfig::parse(&exact).is_ok());
    let mut over = exact.clone();
    over.push('b');
    assert!(matches!(
        RuntimeConfig::parse(&over),
        Err(ManagementError::InvalidConfig(_))
    ));
    assert!(matches!(
        RuntimeConfig::parse("roots = [\"solo\"]\nextra = 1\n"),
        Err(ManagementError::ConfigSyntax(_))
    ));
    assert!(matches!(
        RuntimeConfig::parse(
            "roots = [\"solo\"]\n[[instances]]\nname = \"solo\"\npackage = { id = \"pkg.solo\" }\n"
        ),
        Err(ManagementError::ConfigSyntax(_))
    ));
    assert!(matches!(
        RuntimeConfig::parse("roots = [\"solo\", \"solo\"]\n"),
        Err(ManagementError::InvalidConfig(_))
    ));
    assert!(matches!(
        RuntimeConfig::parse(
            "roots = [\"solo\"]\n[[instances]]\nname = \"bad name\"\npackage = { id = \"pkg.solo\", version = \"1.0.0\" }\n"
        ),
        Err(ManagementError::InvalidConfig(_))
    ));

    let root = scratch("relative-config");
    let package = root.join("nested").join("pkg");
    write_package(
        &package,
        &provider_toml("pkg.solo", "1.0.0"),
        &component(""),
    );
    let cfg_dir = root.join("configs");
    fs::create_dir_all(&cfg_dir).unwrap();
    let cfg_path = cfg_dir.join("runtime.toml");
    let absolute_unused = root.join("absolute-unused");
    assert!(
        absolute_unused.is_absolute(),
        "scratch root must yield an absolute unused package path"
    );
    let absolute_literal = toml::Value::String(
        absolute_unused
            .to_str()
            .expect("absolute scratch path is UTF-8")
            .to_owned(),
    )
    .to_string();
    fs::write(
        &cfg_path,
        format!(
            "collections = [\"../nested/pkg/collection.toml\", {absolute_literal}]\nroots = [\"solo\"]\n[[instances]]\nname = \"solo\"\npackage = {{ id = \"pkg.solo\", version = \"1.0.0\" }}\n"
        ),
    )
    .unwrap();
    let parsed = RuntimeConfig::parse(&fs::read_to_string(&cfg_path).unwrap()).unwrap();
    assert_eq!(parsed.collections[0], PathBuf::from("../nested/pkg/collection.toml"));
    assert_eq!(parsed.collections[1], absolute_unused);
    assert!(parsed.collections[1].is_absolute());

    let cwd = std::env::current_dir().expect("current directory");
    assert_ne!(cfg_dir, cwd, "config already lives outside the process cwd");
    let read = RuntimeConfig::read(&cfg_path).unwrap();
    let resolved_index = cfg_dir.join("../nested/pkg/collection.toml");
    assert_eq!(read.collections[0], resolved_index);
    assert!(read.collections[0].is_absolute());
    assert_ne!(read.collections[0], cwd.join("../nested/pkg/collection.toml"));
    assert_eq!(read.collections[1], absolute_unused);
    assert!(ostler::PluginCollection::read(
        &parsed.collections[0], &ostler::CollectionLimits::default()
    ).is_err());
    let collection = ostler::PluginCollection::read(
        &read.collections[0], &ostler::CollectionLimits::default()
    ).unwrap();
    assert!(read.assembly_request(&new_kernel(), &[collection]).is_ok());

    let big = root.join("big.toml");
    let mut bytes = b"roots = [\"solo\"]\n# ".to_vec();
    bytes.extend(std::iter::repeat_n(b'a', 70_000));
    fs::write(&big, &bytes).unwrap();
    match RuntimeConfig::read(&big).unwrap_err() {
        ManagementError::TooLarge { limit, actual, .. } => {
            assert_eq!(limit, 64 * 1024);
            assert_eq!(actual, 64 * 1024 + 1);
            assert!(bytes.len() > actual);
        }
        other => panic!("{other:?}"),
    }
    let dir_config = root.join("runtime-dir.toml");
    fs::create_dir(&dir_config).unwrap();
    assert!(matches!(
        RuntimeConfig::read(&dir_config),
        Err(ManagementError::NotRegularFile(path)) if path == dir_config
    ));
}

#[test]
fn toml_binding_typo_identifies_the_consumer_alias_and_target() {
    let root = scratch("toml-binding-typo");
    let provider = root.join("provider");
    let consumer = root.join("consumer");
    write_package(
        &provider,
        &provider_toml("pkg.provider", "1.0.0"),
        &component(""),
    );
    write_package(
        &consumer,
        &consumer_toml("pkg.consumer", "1.0.0"),
        &component("forward"),
    );
    let mut host = new_kernel();
    host.register(&provider).unwrap();
    host.register(&consumer).unwrap();

    let config = RuntimeConfig::parse(
        r#"
roots = ["c1", "c2"]

[[instances]]
name = "c1"
package = { id = "pkg.consumer", version = "1.0.0" }
bindings = { dep = "provider" }

[[instances]]
name = "c2"
package = { id = "pkg.consumer", version = "1.0.0" }
bindings = { typo = "provider" }

[[instances]]
name = "provider"
package = { id = "pkg.provider", version = "1.0.0" }
"#,
    )
    .unwrap();

    match expect_err(plan_from_config(&host, &config)) {
        ManagementError::Assembly(error) => assert_eq!(
            error,
            AssemblyError::UndeclaredBinding {
                instance: "c2".into(),
                alias: "typo".into(),
                target: BindingTarget::Batch("provider".into()),
            }
        ),
        other => panic!("expected undeclared binding, got {other:?}"),
    }
}

#[test]
fn only_allowlisted_candidates_run_and_bad_targets_do_not_fall_back() {
    let root = scratch("allowlist");
    let good = root.join("good");
    let hidden = root.join("hidden");
    let odd = root.join("odd");
    let bomb = root.join("bomb");
    let caller = root.join("caller");
    write_package(&good, &provider_toml("pkg.good", "1.0.0"), &component(""));
    write_package(
        &hidden,
        &provider_toml("pkg.hidden", "1.0.0"),
        &component(""),
    );
    write_package(&odd, &other_toml("pkg.odd"), &component(""));
    write_package(
        &bomb,
        &provider_toml("pkg.bomb", "1.0.0"),
        &component("init-fail"),
    );
    write_package(
        &caller,
        &consumer_toml("pkg.caller", "1.0.0"),
        &component("forward"),
    );
    let mut host = new_kernel();
    let loaded = host.load_packages([&good, &hidden, &odd, &bomb, &caller]);
    assert!(loaded.is_success(), "{loaded:?}");
    assert_eq!(loaded.registered.len(), 5);

    let ghost = config(
        &[],
        &["caller"],
        vec![candidate(
            "caller",
            "pkg.caller",
            "1.0.0",
            &[("dep", "ghost")],
        )],
        &[],
    );
    match expect_err(plan_from_config(&host, &ghost)) {
        ManagementError::TargetNotAllowed {
            instance,
            alias,
            target,
        } => {
            assert_eq!(
                (instance, alias, target),
                ("caller".into(), "dep".into(), "ghost".into())
            );
        }
        other => panic!("expected allowlist rejection, got {other:?}"),
    }

    let no_fallback = config(
        &[],
        &["first", "caller"],
        vec![
            candidate("first", "pkg.caller", "1.0.0", &[("dep", "good")]),
            candidate("caller", "pkg.caller", "1.0.0", &[("dep", "odd")]),
            candidate("odd", "pkg.odd", "1.0.0", &[]),
            candidate("good", "pkg.good", "1.0.0", &[]),
        ],
        &[],
    );
    match expect_err(plan_from_config(&host, &no_fallback)) {
        ManagementError::Assembly(error) => assert_eq!(
            error,
            AssemblyError::IncompatibleBinding {
                instance: "caller".into(),
                alias: "dep".into(),
                target: BindingTarget::Batch("odd".into()),
                capability: Box::new(support::cap("echo", "1.0.0")),
            }
        ),
        other => panic!("expected incompatible override, got {other:?}"),
    }

    let hidden_only = config(
        &[],
        &["caller"],
        vec![
            candidate("caller", "pkg.caller", "1.0.0", &[]),
            candidate("odd", "pkg.odd", "1.0.0", &[]),
        ],
        &[],
    );
    assert!(matches!(
        expect_err(plan_from_config(&host, &hidden_only)),
        ManagementError::Assembly(AssemblyError::MissingProvider { .. })
    ));

    let selected = config(
        &[],
        &["caller"],
        vec![
            candidate("caller", "pkg.caller", "1.0.0", &[("dep", "good")]),
            candidate("good", "pkg.good", "1.0.0", &[]),
            candidate("bomb", "pkg.bomb", "1.0.0", &[]),
        ],
        &[],
    );
    let plan = plan_from_config(&host, &selected).unwrap();
    let names: Vec<_> = plan
        .starts()
        .iter()
        .map(|spec| spec.name.as_str())
        .collect();
    assert_eq!(names, vec!["caller", "good"]);
    assert!(host.instances().is_empty());
    let enabled = enable(&mut host, &selected).unwrap();
    assert!(enabled.instance("bomb").is_none());
    assert_eq!(phase_named(&host, "bomb"), None);
    assert_eq!(
        call(
            &mut host,
            enabled.instance("caller").unwrap(),
            "record",
            b"chosen"
        )
        .unwrap(),
        b"provider:1:chosen"
    );

    assert!(matches!(
        expect_err(plan_from_config(&host, &config(&[], &["caller"], vec![], &["missing-old"]))),
        ManagementError::UnknownExisting(name) if name == "missing-old"
    ));
    let stopped = stop_batch(&mut host, &enabled);
    assert!(stopped.is_success(), "{stopped:?}");
    assert!(matches!(
        expect_err(plan_from_config(&host, &config(&[], &["caller"], vec![], &["good"]))),
        ManagementError::ExistingNotRunning(name) if name == "good"
    ));
}

#[test]
fn stop_releases_only_the_new_batch_and_reused_provider_keeps_running() {
    let root = scratch("reuse");
    let provider = root.join("provider");
    let consumer = root.join("consumer");
    write_package(
        &provider,
        &provider_toml("pkg.keeper", "1.0.0"),
        &component(""),
    );
    write_package(
        &consumer,
        &consumer_toml("pkg.caller", "1.0.0"),
        &component("forward"),
    );
    let mut host = new_kernel();
    host.register(&provider).unwrap();
    host.register(&consumer).unwrap();
    let first = enable(
        &mut host,
        &config(
            &[],
            &["keeper"],
            vec![candidate("keeper", "pkg.keeper", "1.0.0", &[])],
            &[],
        ),
    )
    .unwrap();
    let keeper = first.instance("keeper").unwrap();
    let second_cfg = config(
        &[],
        &["caller"],
        vec![candidate(
            "caller",
            "pkg.caller",
            "1.0.0",
            &[("dep", "keeper")],
        )],
        &["keeper", "keeper"],
    );
    let plan = plan_from_config(&host, &second_cfg).unwrap();
    assert_eq!(plan.reused(), &[keeper]);
    assert_eq!(plan.starts().len(), 1);
    assert_eq!(phase_named(&host, "caller"), None);
    let second = enable(&mut host, &second_cfg).unwrap();
    assert_eq!(second.reused(), &[keeper]);
    assert!(second.instance("keeper").is_none());
    let caller = second.instance("caller").unwrap();
    assert_eq!(
        call(&mut host, caller, "record", b"through-old").unwrap(),
        b"provider:1:through-old"
    );
    assert_eq!(
        call(&mut host, keeper, "log", b"").unwrap(),
        b"through-old\n"
    );
    let stopped = stop_batch(&mut host, &second);
    assert!(stopped.is_success(), "{stopped:?}");
    assert_eq!(stopped.results.len(), 1);
    assert_eq!(stopped.results[0].name, "caller");
    assert_eq!(host.snapshot(caller).unwrap().phase, Phase::Ended);
    assert_eq!(host.snapshot(keeper).unwrap().phase, Phase::Running);
    assert_eq!(
        call(&mut host, keeper, "record", b"still-here").unwrap(),
        b"provider:2:still-here"
    );
    assert_eq!(
        call(&mut host, keeper, "count", b"").unwrap(),
        2u32.to_le_bytes()
    );
}

#[test]
fn failed_enable_rolls_back_the_batch_and_leaves_the_shared_provider() {
    let root = scratch("rollback");
    let shared = root.join("shared");
    let bridge = root.join("bridge");
    let failing = root.join("failing");
    write_package(
        &shared,
        &provider_toml("pkg.shared", "1.0.0"),
        &component(""),
    );
    write_package(
        &bridge,
        &consumer_toml("pkg.bridge", "1.0.0"),
        &component("init-record"),
    );
    write_package(
        &failing,
        &consumer_toml("pkg.fail", "1.0.0"),
        &component("init-fail"),
    );
    let mut host = new_kernel();
    host.register(&shared).unwrap();
    host.register(&bridge).unwrap();
    host.register(&failing).unwrap();
    let first = enable(
        &mut host,
        &config(
            &[],
            &["keeper"],
            vec![candidate("keeper", "pkg.shared", "1.0.0", &[])],
            &[],
        ),
    )
    .unwrap();
    let keeper = first.instance("keeper").unwrap();
    let failed = expect_err(enable(
        &mut host,
        &config(
            &[],
            &["failing"],
            vec![
                candidate("failing", "pkg.fail", "1.0.0", &[("dep", "bridge")]),
                candidate("bridge", "pkg.bridge", "1.0.0", &[("dep", "keeper")]),
            ],
            &["keeper"],
        ),
    ));
    match failed {
        ManagementError::Kernel(Error::ActivationFailed { cause, cleanup, .. }) => {
            assert!(cleanup.is_empty(), "{cleanup:?}");
            assert_eq!(*cause, Error::Application(b"init failed".to_vec()));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(host.snapshot(keeper).unwrap().phase, Phase::Running);
    assert_eq!(call(&mut host, keeper, "log", b"").unwrap(), b"init\n");
    assert_eq!(phase_named(&host, "bridge"), Some(Phase::Ended));
    assert_eq!(phase_named(&host, "failing"), Some(Phase::Ended));
    assert_eq!(
        call(&mut host, keeper, "record", b"after").unwrap(),
        b"provider:2:after"
    );
    drop(first);
    assert_eq!(host.snapshot(keeper).unwrap().phase, Phase::Running);
}

#[test]
fn stop_runs_reverse_initialization_order_against_a_live_provider() {
    let root = scratch("stop-order");
    let shared = root.join("shared");
    let mid = root.join("mid");
    let leaf = root.join("leaf");
    write_package(
        &shared,
        &provider_toml("pkg.shared", "1.0.0"),
        &component(""),
    );
    write_package(
        &mid,
        &consumer_toml("pkg.mid", "1.0.0"),
        &component("stamp,cleanup-a"),
    );
    write_package(
        &leaf,
        &consumer_toml("pkg.leaf", "1.0.0"),
        &component("cleanup-b"),
    );
    let mut host = new_kernel();
    host.register(&shared).unwrap();
    host.register(&mid).unwrap();
    host.register(&leaf).unwrap();
    let old = enable(
        &mut host,
        &config(
            &[],
            &["keeper"],
            vec![candidate("keeper", "pkg.shared", "1.0.0", &[])],
            &[],
        ),
    )
    .unwrap();
    let keeper = old.instance("keeper").unwrap();
    let batch = enable(
        &mut host,
        &config(
            &[],
            &["leaf"],
            vec![
                candidate("leaf", "pkg.leaf", "1.0.0", &[("dep", "mid")]),
                candidate("mid", "pkg.mid", "1.0.0", &[("dep", "keeper")]),
            ],
            &["keeper"],
        ),
    )
    .unwrap();
    assert_eq!(batch.reused(), &[keeper]);
    let stopped = stop_batch(&mut host, &batch);
    assert!(stopped.is_success(), "{stopped:?}");
    assert_eq!(
        stopped
            .results
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        vec!["leaf", "mid"]
    );
    assert_eq!(host.snapshot(keeper).unwrap().phase, Phase::Running);
    assert_eq!(call(&mut host, keeper, "log", b"").unwrap(), b"B\nA\n");
    assert_eq!(
        call(&mut host, keeper, "count", b"").unwrap(),
        2u32.to_le_bytes()
    );
    assert_eq!(phase_named(&host, "leaf"), Some(Phase::Ended));
    assert_eq!(phase_named(&host, "mid"), Some(Phase::Ended));
}

#[test]
fn external_consumer_blocks_one_stop_and_is_not_cascaded() {
    let root = scratch("external-consumer");
    let provider = root.join("provider");
    let inner = root.join("inner");
    write_package(
        &provider,
        &provider_toml("pkg.hub", "1.0.0"),
        &component(""),
    );
    write_package(
        &inner,
        &consumer_toml("pkg.inner", "1.0.0"),
        &component("forward"),
    );
    let mut host = new_kernel();
    host.register(&provider).unwrap();
    host.register(&inner).unwrap();
    let enabled = enable(
        &mut host,
        &config(
            &[],
            &["inner"],
            vec![
                candidate("inner", "pkg.inner", "1.0.0", &[("dep", "hub")]),
                candidate("hub", "pkg.hub", "1.0.0", &[]),
            ],
            &[],
        ),
    )
    .unwrap();
    let hub = enabled.instance("hub").unwrap();
    let inner_id = enabled.instance("inner").unwrap();
    let outsider = {
        let artifact = host
            .install(consumer_manifest("outsider", false), &component("forward"))
            .unwrap();
        activate(
            &mut host,
            vec![InstanceSpec::new("outsider", artifact).bind("dep", BindingTarget::Existing(hub))],
        )
        .unwrap()[0]
    };
    let stopped = stop_batch(&mut host, &enabled);
    assert!(!stopped.is_success());
    assert_eq!(stopped.results.len(), 2);
    assert_eq!(stopped.results[0].name, "inner");
    assert!(stopped.results[0].result.is_ok());
    assert_eq!(stopped.results[1].name, "hub");
    assert_eq!(
        stopped.results[1].result.as_ref().unwrap_err(),
        &Error::HasConsumers(vec![outsider])
    );
    assert_eq!(host.snapshot(inner_id).unwrap().phase, Phase::Ended);
    assert_eq!(host.snapshot(hub).unwrap().phase, Phase::Running);
    assert_eq!(host.snapshot(outsider).unwrap().phase, Phase::Running);
    assert_eq!(
        call(&mut host, outsider, "record", b"still-bound").unwrap(),
        b"provider:1:still-bound"
    );
    stop(&mut host, outsider).unwrap();
    let retried = stop_batch(&mut host, &enabled);
    assert!(retried.is_success(), "{retried:?}");
    assert_eq!(host.snapshot(hub).unwrap().phase, Phase::Ended);
    assert_eq!(host.snapshot(outsider).unwrap().phase, Phase::Ended);
}

#[test]
fn package_snapshot_survives_replacement_of_both_files() {
    let root = scratch("snapshot");
    let dir = root.join("pkg");
    write_package(&dir, &provider_toml("pkg.snap", "1.0.0"), &component(""));
    let mut host = new_kernel();
    let info = host.register(&dir).unwrap();
    fs::write(dir.join("plugin.toml"), provider_toml("pkg.snap", "2.0.0")).unwrap();
    fs::write(dir.join("plugin.wasm"), b"replaced-with-garbage").unwrap();
    match expect_err(host.register(&dir)) {
        ManagementError::Kernel(Error::ComponentCompile(_)) => {}
        other => panic!("replacement should be a new failed registration, got {other:?}"),
    }
    assert_eq!(host.packages().len(), 1);
    assert_eq!(host.packages()[0].manifest().version, Version::new(1, 0, 0));
    assert_eq!(host.packages()[0].artifact(), info.artifact());
    let enabled = enable(
        &mut host,
        &config(
            &[],
            &["snap"],
            vec![candidate("snap", "pkg.snap", "1.0.0", &[])],
            &[],
        ),
    )
    .unwrap();
    assert_eq!(
        call(
            &mut host,
            enabled.instance("snap").unwrap(),
            "record",
            b"snapshot"
        )
        .unwrap(),
        b"provider:1:snapshot"
    );
}

#[test]
fn dropping_the_receipt_does_not_call_guest_stop() {
    let root = scratch("drop-receipt");
    let provider = root.join("provider");
    let leaf = root.join("leaf");
    write_package(
        &provider,
        &provider_toml("pkg.keeper", "1.0.0"),
        &component(""),
    );
    write_package(
        &leaf,
        &consumer_toml("pkg.leaf", "1.0.0"),
        &component("cleanup-a"),
    );
    let mut host = new_kernel();
    host.register(&provider).unwrap();
    host.register(&leaf).unwrap();
    let old = enable(
        &mut host,
        &config(
            &[],
            &["keeper"],
            vec![candidate("keeper", "pkg.keeper", "1.0.0", &[])],
            &[],
        ),
    )
    .unwrap();
    let keeper = old.instance("keeper").unwrap();
    let batch = enable(
        &mut host,
        &config(
            &[],
            &["leaf"],
            vec![candidate("leaf", "pkg.leaf", "1.0.0", &[("dep", "keeper")])],
            &["keeper"],
        ),
    )
    .unwrap();
    let leaf_id = batch.instance("leaf").unwrap();
    drop(batch);
    assert_eq!(host.snapshot(leaf_id).unwrap().phase, Phase::Running);
    assert_eq!(call(&mut host, keeper, "log", b"").unwrap(), b"");
    stop(&mut host, leaf_id).unwrap();
    assert_eq!(call(&mut host, keeper, "log", b"").unwrap(), b"A\n");
    assert_eq!(host.snapshot(keeper).unwrap().phase, Phase::Running);
}

#[test]
fn dropped_enable_future_can_be_finished_through_kernel_drive() {
    let root = scratch("drop-future");
    let dir = root.join("pkg");
    write_package(&dir, &provider_toml("pkg.live", "1.0.0"), &component(""));
    let mut host = Kernel::new(Limits {
        fuel_yield_interval: 1,
        ..Limits::default()
    })
    .unwrap();
    host.register(&dir).unwrap();
    let cfg = config(
        &[],
        &["live"],
        vec![candidate("live", "pkg.live", "1.0.0", &[])],
        &[],
    );
    let waker = futures::task::noop_waker();
    let mut fut = Box::pin(host.enable(request(&host, &cfg).unwrap()));
    let polled = fut.as_mut().poll(&mut Context::from_waker(&waker));
    assert!(
        polled.is_pending(),
        "enable finished before a cooperative yield, got {polled:?}"
    );
    drop(fut);

    // The first pending poll may only be the lifecycle lock. Keep driving the
    // kernel the dropped future no longer owns, and require the Initializing
    // snapshot to survive another fuel slice before calling that a yield.
    let mut suspended_polls = 0usize;
    for _ in 0..50_000 {
        match phase_named(&host, "live") {
            Some(Phase::Initializing) => {
                suspended_polls += 1;
                if suspended_polls >= 2 {
                    break;
                }
            }
            Some(Phase::Running) => {
                panic!("reached Running before a fuel yield was visible in a snapshot")
            }
            Some(phase) => panic!("dropped enable future left live in {phase:?}"),
            None if suspended_polls > 0 => panic!("live disappeared after Initializing"),
            None => {}
        }
        let pending = host.poll(&mut Context::from_waker(&waker)).is_pending();
        assert!(
            pending,
            "kernel went idle before a mid-activation fuel yield was observable"
        );
    }
    assert!(
        suspended_polls >= 2,
        "never observed Initializing across a fuel yield after dropping enable"
    );
    assert_eq!(phase_named(&host, "live"), Some(Phase::Initializing));

    block_on(host.drive());
    let id = running(&host, "live");
    assert_eq!(
        call(&mut host, id, "record", b"recovered").unwrap(),
        b"provider:1:recovered"
    );
}

#[test]
fn another_kernels_receipt_cannot_stop_the_same_serial() {
    let root = scratch("foreign-receipt");
    let dir = root.join("pkg");
    write_package(&dir, &provider_toml("pkg.solo", "1.0.0"), &component(""));
    let cfg = config(
        &[],
        &["solo"],
        vec![candidate("solo", "pkg.solo", "1.0.0", &[])],
        &[],
    );
    let mut alpha = new_kernel();
    let mut beta = new_kernel();
    alpha.register(&dir).unwrap();
    beta.register(&dir).unwrap();
    let receipt_a = enable(&mut alpha, &cfg).unwrap();
    let receipt_b = enable(&mut beta, &cfg).unwrap();
    let id_a = receipt_a.instance("solo").unwrap();
    let id_b = receipt_b.instance("solo").unwrap();
    assert_ne!(id_a, id_b);
    let crossed = stop_batch(&mut alpha, &receipt_b);
    assert!(!crossed.is_success());
    assert!(
        crossed
            .results
            .iter()
            .all(|entry| { matches!(entry.result, Err(Error::UnknownInstance)) })
    );
    assert_eq!(alpha.snapshot(id_a).unwrap().phase, Phase::Running);
    assert_eq!(beta.snapshot(id_b).unwrap().phase, Phase::Running);
    assert!(stop_batch(&mut alpha, &receipt_a).is_success());
    assert_eq!(alpha.snapshot(id_a).unwrap().phase, Phase::Ended);
    assert_eq!(beta.snapshot(id_b).unwrap().phase, Phase::Running);
}

#[test]
fn evicted_history_retries_as_unknown_instance() {
    let root = scratch("history");
    let dir = root.join("pkg");
    write_package(&dir, &provider_toml("pkg.solo", "1.0.0"), &component(""));
    let mut host = Kernel::new(Limits {
        max_history: 0,
        ..Limits::default()
    })
    .unwrap();
    host.register(&dir).unwrap();
    let enabled = enable(
        &mut host,
        &config(
            &[],
            &["solo"],
            vec![candidate("solo", "pkg.solo", "1.0.0", &[])],
            &[],
        ),
    )
    .unwrap();
    let id = enabled.instance("solo").unwrap();
    assert!(stop_batch(&mut host, &enabled).is_success());
    assert_eq!(host.snapshot(id).unwrap_err(), Error::UnknownInstance);
    let retried = stop_batch(&mut host, &enabled);
    assert!(!retried.is_success());
    assert_eq!(
        retried.results[0].result.as_ref().unwrap_err(),
        &Error::UnknownInstance
    );
}

#[test]
fn low_level_activate_cancellation_remains_available() {
    let root = scratch("cancel-plan");
    let dir = root.join("pkg");
    write_package(
        &dir,
        &provider_toml("pkg.bomb", "1.0.0"),
        &component("init-fail"),
    );
    let mut host = new_kernel();
    host.register(&dir).unwrap();
    let cfg = config(
        &[],
        &["bomb"],
        vec![candidate("bomb", "pkg.bomb", "1.0.0", &[])],
        &[],
    );
    let plan = plan_from_config(&host, &cfg).unwrap();
    assert!(host.instances().is_empty());
    let operation = host.prepare_activation(plan).unwrap();
    assert_eq!(operation.cancel(), CancelResult::QueuedCancelled);
    block_on(host.drive());
    assert!(matches!(block_on(operation.wait()), Err(Error::Cancelled)));
    assert!(host.instances().is_empty());
}

fn package_id(id: &str, version: &str) -> PackageId {
    PackageId {
        id: id.into(),
        version: Version::parse(version).expect("version"),
    }
}

#[test]
fn explicit_preloading_without_roots_and_request_conversion_do_not_read_collections() {
    let root = scratch("no-roots");
    let listed = root.join("listed");
    let unread = root.join("unread");
    write_package(
        &listed,
        &provider_toml("pkg.listed", "1.0.0"),
        &component(""),
    );
    write_package(
        &unread,
        &provider_toml("pkg.unread", "1.0.0"),
        &component(""),
    );

    let mut host = new_kernel();
    let report = host.load_packages([&listed]);
    assert!(report.is_success(), "{report:?}");
    assert_eq!(report.registered.len(), 1);
    assert_eq!(report.registered[0].directory(), listed.as_path());
    assert!(
        host.instances().is_empty(),
        "registration must not start guests"
    );
    assert_eq!(host.packages().len(), 1);

    let parsed = RuntimeConfig::parse(
        "collections = [\"unread/collection.toml\"]\n[[instances]]\nname = \"solo\"\npackage = { id = \"pkg.unread\", version = \"1.0.0\" }\n",
    )
    .unwrap();
    assert!(parsed.roots.is_empty());
    match expect_err(parsed.assembly_request(&host, &[])) {
        ManagementError::Assembly(AssemblyError::EmptyRoots) => {}
        other => panic!("expected EmptyRoots, got {other:?}"),
    }
    assert!(host.package(&package_id("pkg.unread", "1.0.0")).is_none());
    assert!(host.instances().is_empty());

    let with_roots = config(
        std::slice::from_ref(&unread),
        &["solo"],
        vec![candidate("solo", "pkg.unread", "1.0.0", &[])],
        &[],
    );
    match expect_err(with_roots.assembly_request(&host, &[])) {
        ManagementError::UnknownPackage { instance, package } => {
            assert_eq!(instance, "solo");
            assert_eq!(package, package_id("pkg.unread", "1.0.0"));
        }
        other => panic!("enable conversion must not read packages, got {other:?}"),
    }
    assert!(host.package(&package_id("pkg.unread", "1.0.0")).is_none());

    let artifact = host
        .package(&package_id("pkg.listed", "1.0.0"))
        .unwrap()
        .artifact();
    let enabled = block_on(host.enable(
        AssemblyRequest::new(["listed"]).allow_start(InstanceSpec::new("listed", artifact)),
    ))
    .unwrap();
    assert_eq!(phase_named(&host, "listed"), Some(Phase::Running));
    assert_eq!(host.packages().len(), 1);
    assert!(host.package(&package_id("pkg.unread", "1.0.0")).is_none());
    assert!(enabled.instance("listed").is_some());
}

#[test]
fn raw_install_does_not_occupy_directory_identity_or_a_failed_register_slot() {
    let root = scratch("identity-quota");
    let dir = root.join("registered");
    let duplicate = root.join("duplicate");
    let bytes = component("");
    write_package(&dir, &provider_toml("pkg.same", "1.0.0"), &bytes);
    write_package(
        &duplicate,
        &provider_toml("pkg.same", "1.0.0"),
        b"not a component",
    );
    let identity = package_id("pkg.same", "1.0.0");

    let mut host = Kernel::new(Limits {
        max_artifacts: 3,
        ..Limits::default()
    })
    .unwrap();
    let manifest = provider_manifest("pkg.same");
    let first = host.install(manifest.clone(), &bytes).unwrap();
    let second = host.install(manifest, &bytes).unwrap();
    assert_ne!(first, second);
    assert!(host.packages().is_empty());
    assert!(host.package(&identity).is_none());

    let registered = host.register(&dir).unwrap();
    assert_ne!(registered.artifact(), first);
    assert_ne!(registered.artifact(), second);
    assert_eq!(registered.directory(), dir.as_path());
    let found = host.package(&identity).unwrap();
    assert_eq!(found.artifact(), registered.artifact());
    assert_eq!(found.directory(), dir.as_path());
    assert_eq!(host.packages().len(), 1);

    match expect_err(host.register(&duplicate)) {
        ManagementError::DuplicatePackage(package) => assert_eq!(package, identity),
        other => panic!("duplicate must fail before compile or quota, got {other:?}"),
    }
    assert_eq!(host.packages().len(), 1);
    assert_eq!(
        host.package(&identity).unwrap().artifact(),
        registered.artifact()
    );
    assert_eq!(host.package(&identity).unwrap().directory(), dir.as_path());

    let mut fresh = Kernel::new(Limits {
        max_artifacts: 1,
        ..Limits::default()
    })
    .unwrap();
    let broken = root.join("broken");
    write_package(
        &broken,
        &provider_toml("pkg.broken", "1.0.0"),
        b"not a component",
    );
    assert!(matches!(
        expect_err(fresh.register(&broken)),
        ManagementError::Kernel(Error::ComponentCompile(_))
    ));
    assert!(fresh.packages().is_empty());
    assert!(fresh.package(&package_id("pkg.broken", "1.0.0")).is_none());
    let installed = fresh
        .install(provider_manifest("pkg.later"), &bytes)
        .unwrap();
    assert!(fresh.packages().is_empty());
    let enabled = block_on(fresh.enable(
        AssemblyRequest::new(["later"]).allow_start(InstanceSpec::new("later", installed)),
    ))
    .unwrap();
    assert_eq!(
        call(
            &mut fresh,
            enabled.instance("later").unwrap(),
            "record",
            b"after-bad"
        )
        .unwrap(),
        b"provider:1:after-bad"
    );
    assert!(matches!(
        expect_err(fresh.register(&dir)),
        ManagementError::Kernel(Error::ResourceLimit(resource)) if resource == "artifacts"
    ));
}

#[test]
fn programmatic_request_forwards_without_runtime_config() {
    let mut host = new_kernel();
    let provider = host
        .install(provider_manifest("lab.recorder"), &component(""))
        .unwrap();
    let consumer = host
        .install(
            consumer_manifest("lab.forwarder", false),
            &component("forward"),
        )
        .unwrap();
    assert!(host.packages().is_empty());
    assert!(host.instances().is_empty());

    let enabled = block_on(
        host.enable(
            AssemblyRequest::new(["caller-beta"])
                .allow_start(InstanceSpec::new("counter-alpha", provider))
                .allow_start(
                    InstanceSpec::new("caller-beta", consumer)
                        .bind("dep", BindingTarget::Batch("counter-alpha".into())),
                ),
        ),
    )
    .unwrap();
    let caller = enabled.instance("caller-beta").unwrap();
    let counter = enabled.instance("counter-alpha").unwrap();
    let handle = host.capability(caller, "echo").unwrap();
    let operation = host
        .submit(&handle, "record", b"from-caller".to_vec())
        .unwrap();
    let response = block_on(async { futures::join!(host.drive(), operation.wait()).1 }).unwrap();
    assert_eq!(response, b"provider:1:from-caller");
    assert_ne!(response, b"from-caller");
    assert_eq!(
        call(&mut host, counter, "log", b"").unwrap(),
        b"from-caller\n"
    );
    assert_eq!(
        call(&mut host, counter, "count", b"").unwrap(),
        1u32.to_le_bytes()
    );
    assert_eq!(
        call(&mut host, caller, "record", b"again").unwrap(),
        b"provider:2:again"
    );
    let stopped = stop_batch(&mut host, &enabled);
    assert!(stopped.is_success(), "{stopped:?}");
    assert_eq!(
        stopped
            .results
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        vec!["caller-beta", "counter-alpha"]
    );
    assert_eq!(host.snapshot(caller).unwrap().phase, Phase::Ended);
    assert_eq!(host.snapshot(counter).unwrap().phase, Phase::Ended);
}
