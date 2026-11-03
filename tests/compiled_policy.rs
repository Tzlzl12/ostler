mod support;

use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

use kernel::{
    AssemblyError, BehaviorPolicy, BindingTarget, Error, Kernel, Limits, ManagementError,
    RuntimeConfig, RuntimeInstance,
};
use semver::Version;
use support::{activate, call, component, consumer_manifest, provider_manifest, spec};

const COUNTER: &str = "target/policy-fixture-packages/counter";
const CALLER: &str = "target/policy-fixture-packages/caller";
const SIBLING: &str = "target/policy-fixture-packages/sibling";
const EXTRA: &str = "target/policy-fixture-packages/extra";
const FOURTH: &str = "target/policy-fixture-packages/fourth";

struct BuildLock(File);

impl Drop for BuildLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn denied(error: &Error, behavior: &str) {
    match error {
        Error::BehaviorDenied { behavior: got, .. } => assert_eq!(*got, behavior),
        other => panic!("expected BehaviorDenied for {behavior}, got {other:?}"),
    }
}

fn denied_target(error: &Error, behavior: &str, target: &str) {
    match error {
        Error::BehaviorDenied {
            behavior: got,
            target: got_target,
        } => {
            assert_eq!(*got, behavior);
            assert_eq!(got_target.as_deref(), Some(target));
        }
        other => panic!("expected BehaviorDenied for {behavior}, got {other:?}"),
    }
}

fn provider_toml(id: &str) -> String {
    format!(
        "id = \"{id}\"\nversion = \"1.0.0\"\n\n[[provides]]\nname = \"echo\"\nversion = \"1.0.0\"\n"
    )
}

fn consumer_toml(id: &str) -> String {
    format!(
        "id = \"{id}\"\nversion = \"1.0.0\"\n\n[[provides]]\nname = \"echo\"\nversion = \"1.0.0\"\n\n[[requires]]\nalias = \"dep\"\ncapability = {{ name = \"echo\", version = \"1.0.0\" }}\n"
    )
}

fn write_package(dir: &Path, manifest: &str, wasm: &[u8]) {
    fs::create_dir_all(dir).expect("package dir");
    fs::write(dir.join("plugin.toml"), manifest).expect("manifest");
    fs::write(dir.join("plugin.wasm"), wasm).expect("component");
}

fn candidate(name: &str, id: &str, bindings: &[(&str, &str)]) -> RuntimeInstance {
    RuntimeInstance {
        name: name.into(),
        package: kernel::PackageId {
            id: id.into(),
            version: Version::new(1, 0, 0),
        },
        bindings: bindings
            .iter()
            .map(|(alias, target)| ((*alias).to_owned(), (*target).to_owned()))
            .collect(),
    }
}

fn same_policy(actual: &BehaviorPolicy, expected: BehaviorPolicy) {
    assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
}

fn fixture_target() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/policy-fixtures")
}

fn kernel_path_toml() -> String {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = root
        .to_str()
        .expect("kernel crate root must be valid UTF-8");
    toml::Value::String(root.to_owned()).to_string()
}

fn lock_cargo() -> (BuildLock, PathBuf) {
    let target = fixture_target();
    fs::create_dir_all(&target).expect("policy fixture target");
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(target.join("build.lock"))
        .expect("policy fixture lock");
    file.lock().expect("lock policy fixture cargo");
    (BuildLock(file), target)
}

fn cargo(manifest: &Path, target: &Path, subcommand: &str, args: &[&str]) -> std::process::Output {
    let mut command = Command::new("cargo");
    command.env("CARGO_BUILD_JOBS", "2");
    command.env("CARGO_TERM_COLOR", "never");
    command.env("CARGO_TARGET_DIR", target);
    command.arg("--offline");
    command.arg(subcommand);
    command.arg("--manifest-path").arg(manifest);
    command.args(args);
    if subcommand != "generate-lockfile" {
        command.args(["-j2", "--target-dir"]).arg(target);
    }
    command.output().expect("spawn cargo")
}

fn assert_no_build_script(dir: &Path) {
    assert!(!dir.join("build.rs").exists(), "{}", dir.display());
}

#[test]
fn default_false_and_empty_grants_match_and_deny_before_io() {
    let closed = kernel::behavior_policy!("tests/policy-fixtures/policies/closed.toml");
    let falses = kernel::behavior_policy!("tests/policy-fixtures/policies/false.toml");
    let empty = kernel::behavior_policy!("tests/policy-fixtures/policies/empty-list.toml",);
    let open = kernel::behavior_policy!("tests/policy-fixtures/policies/open.toml");
    same_policy(&closed, BehaviorPolicy::default());
    same_policy(&falses, BehaviorPolicy::default());
    same_policy(&empty, BehaviorPolicy::default());
    same_policy(
        &open,
        BehaviorPolicy::default()
            .allow_config_read()
            .allow_package_loading()
            .allow_dependency_start()
            .allow_existing_instances(),
    );

    let missing_config = PathBuf::from(format!(
        "target/policy-fixture-packages/missing-config-{}.toml",
        std::process::id()
    ));
    assert!(!missing_config.exists());
    match Kernel::builder()
        .policy(closed)
        .config_file(&missing_config)
        .prepare()
    {
        Err(ManagementError::Kernel(error)) => denied(&error, "configuration file reading"),
        other => panic!("default macro policy must deny before Io: {other:?}"),
    }
    match Kernel::builder()
        .policy(kernel::behavior_policy!(
            "tests/policy-fixtures/policies/open.toml"
        ))
        .config_file(&missing_config)
        .prepare()
    {
        Err(ManagementError::Io { path, source }) => {
            assert_eq!(path, std::path::absolute(&missing_config).unwrap());
            assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
        }
        other => panic!("config_read grant must surface Io: {other:?}"),
    }
    assert!(!missing_config.exists());

    let absent = PathBuf::from("target/policy-fixture-packages/absent-package");
    assert!(!absent.exists());
    let absolute = std::path::absolute(&absent).unwrap();
    let mut denied_kernel = Kernel::with_policy(Limits::default(), falses).unwrap();
    match denied_kernel.register(&absent) {
        Err(ManagementError::Kernel(error)) => {
            denied_target(
                &error,
                "package directory loading",
                &absolute.display().to_string(),
            );
        }
        other => panic!("false package_loading must deny before Io: {other:?}"),
    }
    let mut empty_kernel = Kernel::with_policy(Limits::default(), empty).unwrap();
    match empty_kernel.register(&absent) {
        Err(ManagementError::Kernel(error)) => {
            denied_target(
                &error,
                "package directory loading",
                &absolute.display().to_string(),
            );
        }
        other => panic!("empty directory list must deny before Io: {other:?}"),
    }
    let mut opened = Kernel::with_policy(
        Limits::default(),
        kernel::behavior_policy!("tests/policy-fixtures/policies/open.toml"),
    )
    .unwrap();
    match opened.register(&absent) {
        Err(ManagementError::Io { path, source }) => {
            assert_eq!(path, absolute.join("plugin.toml"));
            assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
        }
        other => panic!("unrestricted loading must reach Io: {other:?}"),
    }
    assert!(!absent.exists());
}

#[test]
fn exact_appended_and_open_grants_match_and_run_record_count() {
    let _ = fs::remove_dir_all("target/policy-fixture-packages");
    let counter = PathBuf::from(COUNTER);
    let caller = PathBuf::from(CALLER);
    let sibling = PathBuf::from(SIBLING);
    let extra = PathBuf::from(EXTRA);
    let fourth = PathBuf::from(FOURTH);
    let wasm = component("");
    let forwarded = component("forward");
    write_package(&counter, &provider_toml("pkg.counter"), &wasm);
    write_package(&caller, &consumer_toml("pkg.caller"), &forwarded);
    write_package(&sibling, &provider_toml("pkg.sibling"), &wasm);
    write_package(&extra, &provider_toml("pkg.extra"), &wasm);
    write_package(&fourth, &provider_toml("pkg.fourth"), &wasm);

    let dirs = kernel::behavior_policy!("tests/policy-fixtures/policies/dirs.toml");
    same_policy(
        &dirs,
        BehaviorPolicy::default()
            .allow_package_directory(COUNTER)
            .allow_package_directory(CALLER)
            .allow_dependency_start(),
    );
    let appended = kernel::behavior_policy!("tests/policy-fixtures/policies/dirs.toml")
        .allow_package_directory(EXTRA);
    same_policy(
        &appended,
        BehaviorPolicy::default()
            .allow_package_directory(COUNTER)
            .allow_package_directory(CALLER)
            .allow_package_directory(EXTRA)
            .allow_dependency_start(),
    );
    let not_narrowed = kernel::behavior_policy!("tests/policy-fixtures/policies/open.toml")
        .allow_package_directory(COUNTER);
    same_policy(
        &not_narrowed,
        BehaviorPolicy::default()
            .allow_config_read()
            .allow_package_loading()
            .allow_dependency_start()
            .allow_existing_instances()
            .allow_package_directory(COUNTER),
    );

    let mut exact = Kernel::with_policy(Limits::default(), dirs).unwrap();
    assert_eq!(
        exact.register(&counter).unwrap().directory(),
        std::path::absolute(&counter).unwrap()
    );
    assert!(exact.register(&caller).is_ok());
    for blocked in [&sibling, &extra, &fourth] {
        match exact.register(blocked) {
            Err(ManagementError::Kernel(error)) => denied_target(
                &error,
                "package directory loading",
                &std::path::absolute(blocked).unwrap().display().to_string(),
            ),
            other => panic!("exact list must not cover {}: {other:?}", blocked.display()),
        }
    }

    let mut wider = Kernel::with_policy(Limits::default(), appended).unwrap();
    assert!(wider.register(&extra).is_ok());
    match wider.register(&fourth) {
        Err(ManagementError::Kernel(error)) => denied(&error, "package directory loading"),
        other => panic!("append must not become an allow-all: {other:?}"),
    }

    let mut still_open = Kernel::with_policy(Limits::default(), not_narrowed).unwrap();
    assert!(
        still_open.register(&sibling).is_ok(),
        "allow_package_directory must not narrow an all-directory grant"
    );

    let requested = RuntimeConfig {
        packages: vec![counter.clone(), caller.clone()],
        roots: vec!["caller-beta".into()],
        instances: vec![
            candidate("counter-alpha", "pkg.counter", &[]),
            candidate("caller-beta", "pkg.caller", &[]),
        ],
        ..RuntimeConfig::default()
    };
    let mut loading = Kernel::with_policy(
        Limits::default(),
        kernel::behavior_policy!("tests/policy-fixtures/policies/loading.toml"),
    )
    .unwrap();
    same_policy(
        &kernel::behavior_policy!("tests/policy-fixtures/policies/loading.toml"),
        BehaviorPolicy::default().allow_package_loading(),
    );
    match loading.configure(requested.clone()) {
        Err(ManagementError::Assembly(AssemblyError::Kernel(error))) => {
            denied_target(&error, "automatic dependency startup", "counter-alpha");
        }
        other => panic!("loading-only macro policy must deny auto start: {other:?}"),
    }
    assert!(loading.instances().is_empty());

    let mut started = Kernel::with_policy(
        Limits::default(),
        kernel::behavior_policy!("tests/policy-fixtures/policies/dirs.toml"),
    )
    .unwrap();
    let operation = started.configure(requested).expect("dependency grant");
    let enabled = futures::executor::block_on(support::wait(&mut started, operation)).unwrap();
    let caller_id = enabled.instance("caller-beta").unwrap();
    let counter_id = enabled.instance("counter-alpha").unwrap();
    let response = call(&mut started, caller_id, "record", b"via-policy").unwrap();
    assert_eq!(response, b"provider:1:via-policy");
    assert_ne!(response, b"via-policy");
    assert_eq!(
        call(&mut started, counter_id, "count", b"").unwrap(),
        1u32.to_le_bytes()
    );
}

#[test]
fn runtime_config_cannot_self_authorize_existing_ids() {
    match RuntimeConfig::parse("existing_instances = true\nallow_existing = [\"keeper\"]\n") {
        Err(ManagementError::ConfigSyntax(_)) => {}
        other => panic!("a runtime document must not accept a policy field: {other:?}"),
    }
    match RuntimeConfig::parse("instance_id = \"keeper\"\n") {
        Err(ManagementError::ConfigSyntax(_)) => {}
        other => panic!("a runtime document must not accept an instance id field: {other:?}"),
    }

    let mut kernel = Kernel::with_policy(
        Limits::default(),
        kernel::behavior_policy!("tests/policy-fixtures/policies/closed.toml"),
    )
    .unwrap();
    let provider = kernel
        .install(provider_manifest("pkg.hub"), &component(""))
        .unwrap();
    let caller = kernel
        .install(consumer_manifest("pkg.leaf", false), &component("forward"))
        .unwrap();
    let keeper = activate(&mut kernel, vec![spec("keeper", provider)]).unwrap()[0];
    let requested = RuntimeConfig {
        roots: vec!["leaf".into()],
        instances: vec![candidate("leaf", "pkg.leaf", &[("dep", "keeper")])],
        allow_existing: vec!["keeper".into()],
        ..RuntimeConfig::default()
    };
    match requested.assembly_request(&kernel) {
        Err(ManagementError::Kernel(error)) => denied(&error, "existing instance reuse"),
        other => panic!("allow_existing in RuntimeConfig is not a grant: {other:?}"),
    }
    match kernel.activate(vec![
        spec("leaf", caller).bind("dep", BindingTarget::Existing(keeper)),
    ]) {
        Err(error) => denied(&error, "existing instance reuse"),
        other => panic!("ungranted incarnation must stay denied: {other:?}"),
    }

    kernel
        .grant_existing(keeper)
        .expect("host grant for this incarnation");
    let leaf = activate(
        &mut kernel,
        vec![spec("leaf", caller).bind("dep", BindingTarget::Existing(keeper))],
    )
    .unwrap()[0];
    let response = call(&mut kernel, leaf, "record", b"granted-id").unwrap();
    assert_eq!(response, b"provider:1:granted-id");
    assert_ne!(response, b"granted-id");
    assert_eq!(
        call(&mut kernel, keeper, "count", b"").unwrap(),
        1u32.to_le_bytes()
    );
}

#[test]
fn directory_escapes_match_independent_rust_strings() {
    let raw = include_str!("policy-fixtures/policies/escapes.toml");
    assert!(
        raw.contains(r#"\""#),
        "fixture must keep a TOML quote escape"
    );
    assert!(
        raw.contains(r"\\"),
        "fixture must keep a TOML backslash escape"
    );
    assert!(
        raw.contains(r"\n"),
        "fixture must keep a TOML newline escape"
    );
    assert!(raw.contains('Δ') && raw.contains('你'));
    let expected_dirs = ["say \"hi\"", "a\\b", "line\nbreak", "Δ你"];
    assert_ne!(raw, expected_dirs.join("\n"));
    let compiled = kernel::behavior_policy!("tests/policy-fixtures/policies/escapes.toml");
    let mut built = BehaviorPolicy::default();
    for directory in expected_dirs {
        built = built.allow_package_directory(directory);
    }
    same_policy(&compiled, built);
}

#[test]
fn renamed_dependency_runs_the_compiled_policy() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/policy-fixtures/renamed");
    assert_no_build_script(&fixture);
    let manifest_text = fs::read_to_string(fixture.join("Cargo.toml")).unwrap();
    assert!(manifest_text.contains("package = \"kernel\""));
    assert!(manifest_text.contains("host ="));
    let source = fs::read_to_string(fixture.join("src/main.rs")).unwrap();
    assert!(source.contains("host::behavior_policy!"));
    assert!(!source.contains("kernel::behavior_policy!"));
    let (_lock, target) = lock_cargo();
    let manifest = fixture.join("Cargo.toml");
    let built = cargo(&manifest, &target, "build", &["--locked"]);
    assert!(
        built.status.success(),
        "renamed consumer failed:\n{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let bin = target.join("debug").join(format!(
        "policy-renamed-host{}",
        std::env::consts::EXE_SUFFIX
    ));
    let ran = Command::new(&bin)
        .current_dir(&fixture)
        .output()
        .expect("run renamed");
    assert!(
        ran.status.success(),
        "renamed binary failed:\n{}{}",
        String::from_utf8_lossy(&ran.stdout),
        String::from_utf8_lossy(&ran.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&ran.stdout).trim(), "renamed-ok");
}

#[test]
fn reexported_macro_runs_without_a_direct_kernel_dependency() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/policy-fixtures");
    let library = root.join("reexport-lib");
    let consumer = root.join("reexport-consumer");
    assert_no_build_script(&library);
    assert_no_build_script(&consumer);
    assert!(!library.join("policy.toml").exists());
    let manifest_text = fs::read_to_string(consumer.join("Cargo.toml")).unwrap();
    assert!(!manifest_text.contains("kernel"), "{manifest_text}");
    let source = fs::read_to_string(consumer.join("src/main.rs")).unwrap();
    assert!(source.contains("policy_reexport::behavior_policy!"));
    let (_lock, target) = lock_cargo();
    let built = cargo(
        &consumer.join("Cargo.toml"),
        &target,
        "build",
        &["--locked"],
    );
    assert!(
        built.status.success(),
        "reexport consumer failed:\n{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let bin = target.join("debug").join(format!(
        "policy-reexport-consumer{}",
        std::env::consts::EXE_SUFFIX
    ));
    let ran = Command::new(&bin)
        .current_dir(&consumer)
        .output()
        .expect("run reexport");
    assert!(
        ran.status.success(),
        "reexport binary failed:\n{}{}",
        String::from_utf8_lossy(&ran.stdout),
        String::from_utf8_lossy(&ran.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&ran.stdout).trim(), "reexport-io");
}

#[test]
fn policy_file_edits_rebuild_without_rewriting_a_finished_binary() {
    let (_lock, target) = lock_cargo();
    let scratch = target.join("scratch-rebuild");
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(scratch.join("src")).unwrap();
    fs::write(
        scratch.join("Cargo.toml"),
        format!(
            "[package]\nname = \"policy-rebuild-probe\"\nversion = \"0.1.0\"\nedition = \"2024\"\npublish = false\n\n[workspace]\n\n[dependencies]\nkernel = {{ path = {} }}\n\n[profile.dev]\ndebug = 1\n",
            kernel_path_toml()
        ),
    )
    .unwrap();
    assert_no_build_script(&scratch);
    let policy = scratch.join("policy.toml");
    let source = format!(
        "fn main() {{\n    let policy = kernel::behavior_policy!({:?});\n    let missing = std::path::Path::new(\"rebuild-missing-runtime.toml\");\n    match kernel::Kernel::builder().policy(policy).config_file(missing).prepare() {{\n        Err(kernel::ManagementError::Kernel(kernel::Error::BehaviorDenied {{ behavior, .. }})) => {{\n            assert_eq!(behavior, \"configuration file reading\");\n            assert!(!missing.exists());\n            println!(\"config-denied\");\n        }}\n        Err(kernel::ManagementError::Io {{ source, .. }}) => {{\n            assert_eq!(source.kind(), std::io::ErrorKind::NotFound);\n            assert!(!missing.exists());\n            println!(\"config-io\");\n        }}\n        other => panic!(\"{{other:?}}\"),\n    }}\n}}\n",
        policy,
    );
    fs::write(scratch.join("src/main.rs"), source).unwrap();
    fs::write(&policy, "config_read = false\n").unwrap();
    let manifest = scratch.join("Cargo.toml");
    let locked = cargo(&manifest, &target, "generate-lockfile", &[]);
    assert!(
        locked.status.success(),
        "{}",
        String::from_utf8_lossy(&locked.stderr)
    );

    let built = cargo(&manifest, &target, "build", &["--locked"]);
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let bin = target.join("debug").join(format!(
        "policy-rebuild-probe{}",
        std::env::consts::EXE_SUFFIX
    ));
    let first = run_probe(&bin);
    assert_eq!(first, "config-denied");
    let first_bytes = fs::read(&bin).unwrap();
    let first_mtime = mtime(&bin);

    fs::write(&policy, "config_read = false\nnot_a_policy_field = true\n").unwrap();
    let failed = cargo(&manifest, &target, "build", &["--locked"]);
    assert!(
        !failed.status.success(),
        "unknown field must fail the next build"
    );
    let failed_text = String::from_utf8_lossy(&failed.stderr);
    assert!(failed_text.contains("unknown field"), "{failed_text}");
    assert!(failed_text.contains("not_a_policy_field"), "{failed_text}");
    assert_eq!(
        fs::read(&bin).unwrap(),
        first_bytes,
        "failed rebuild must keep the old binary"
    );
    assert_eq!(mtime(&bin), first_mtime);
    assert_eq!(run_probe(&bin), "config-denied");

    fs::write(&policy, "config_read = true\n").unwrap();
    let rebuilt = cargo(&manifest, &target, "build", &["--locked"]);
    assert!(
        rebuilt.status.success(),
        "{}",
        String::from_utf8_lossy(&rebuilt.stderr)
    );
    assert_ne!(fs::read(&bin).unwrap(), first_bytes);
    assert_eq!(run_probe(&bin), "config-io");
    let granted_bytes = fs::read(&bin).unwrap();

    fs::remove_file(&policy).unwrap();
    assert_eq!(run_probe(&bin), "config-io");
    assert_eq!(fs::read(&bin).unwrap(), granted_bytes);
    let deleted = cargo(&manifest, &target, "build", &["--locked"]);
    assert!(
        !deleted.status.success(),
        "deleted policy source must fail the next build"
    );
    let deleted_text = String::from_utf8_lossy(&deleted.stderr);
    assert!(deleted_text.contains("policy.toml"), "{deleted_text}");
    assert_eq!(fs::read(&bin).unwrap(), granted_bytes);
    assert_eq!(run_probe(&bin), "config-io");
}

fn run_probe(bin: &Path) -> String {
    let output = Command::new(bin).output().expect("run probe");
    assert!(
        output.status.success(),
        "{} failed:\n{}{}",
        bin.display(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn mtime(path: &Path) -> SystemTime {
    fs::metadata(path).unwrap().modified().unwrap()
}

#[test]
fn rejected_policy_sources_fail_with_stable_diagnostics() {
    let (_lock, target) = lock_cargo();
    let scratch = target.join("scratch-reject");
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(scratch.join("src")).unwrap();
    fs::write(
        scratch.join("Cargo.toml"),
        format!(
            "[package]\nname = \"policy-reject-probe\"\nversion = \"0.1.0\"\nedition = \"2024\"\npublish = false\n\n[workspace]\n\n[dependencies]\nkernel = {{ path = {} }}\n\n[profile.dev]\ndebug = 1\n",
            kernel_path_toml()
        ),
    )
    .unwrap();
    assert_no_build_script(&scratch);
    let manifest = scratch.join("Cargo.toml");
    let policy = scratch.join("policy.toml");
    let literal_main =
        "fn main() {\n    let _policy = kernel::behavior_policy!(\"policy.toml\");\n}\n";
    let non_literal = "fn main() {\n    let path = \"policy.toml\";\n    let _policy = kernel::behavior_policy!(path);\n}\n";
    fs::write(scratch.join("src/main.rs"), literal_main).unwrap();
    fs::write(&policy, "config_read = false\n").unwrap();
    let locked = cargo(&manifest, &target, "generate-lockfile", &[]);
    assert!(
        locked.status.success(),
        "{}",
        String::from_utf8_lossy(&locked.stderr)
    );
    let ok = cargo(&manifest, &target, "check", &["--locked"]);
    assert!(
        ok.status.success(),
        "legal source should check: {}",
        String::from_utf8_lossy(&ok.stderr)
    );

    let mut long_list = String::from("package_loading = [\n");
    for index in 0..2048 {
        long_list.push_str(&format!("  \"d{index}\",\n"));
    }
    long_list.push_str("]\n");
    assert!(
        long_list.len() < 64 * 1024,
        "long package_loading list is {} bytes",
        long_list.len()
    );
    fs::write(&policy, &long_list).unwrap();
    let long_ok = cargo(&manifest, &target, "check", &["--locked"]);
    assert!(
        long_ok.status.success(),
        "{}",
        String::from_utf8_lossy(&long_ok.stderr)
    );

    let cases: &[(&str, &[&str])] = &[
        ("config_read = 1\n", &["invalid type", "config_read"]),
        (
            "package_loading = \"nope\"\n",
            &["did not match any variant", "package_loading"],
        ),
        (
            "dependency_start = [\"no\"]\n",
            &["invalid type", "dependency_start"],
        ),
        (
            "existing_instances = \"yes\"\n",
            &["invalid type", "existing_instances"],
        ),
        (
            "not_a_policy_field = true\n",
            &["unknown field", "not_a_policy_field"],
        ),
        ("instance_id = \"abc\"\n", &["unknown field", "instance_id"]),
        ("packages = [\".\"]\n", &["unknown field", "packages"]),
        (
            "allow_existing = [\"keeper\"]\n",
            &["unknown field", "allow_existing"],
        ),
        ("package_loading = [\"\"]\n", &["empty directory"]),
        ("config_read =\n", &["TOML parse error"]),
        (&"a".repeat(64 * 1024 + 1), &["source exceeds 64 KiB"]),
    ];
    for (text, needles) in cases {
        fs::write(&policy, text).unwrap();
        expect_failure(&manifest, &target, needles);
    }

    fs::remove_file(&policy).unwrap();
    expect_failure(&manifest, &target, &["policy "]);

    fs::write(&policy, [0xFFu8, 0xFE]).unwrap();
    expect_failure(&manifest, &target, &["UTF-8"]);

    fs::remove_file(&policy).unwrap();
    fs::create_dir(&policy).unwrap();
    expect_failure(&manifest, &target, &["not a regular file"]);
    fs::remove_dir(&policy).unwrap();

    fs::write(scratch.join("src/main.rs"), non_literal).unwrap();
    fs::write(&policy, "config_read = false\n").unwrap();
    expect_failure(&manifest, &target, &["no rules expected"]);
}

#[test]
fn compiled_open_policy_reuses_existing_without_grant_existing() {
    let mut kernel = Kernel::with_policy(
        Limits::default(),
        kernel::behavior_policy!("tests/policy-fixtures/policies/open.toml"),
    )
    .unwrap();
    let provider = kernel
        .install(provider_manifest("pkg.hub"), &component(""))
        .unwrap();
    let caller = kernel
        .install(consumer_manifest("pkg.leaf", false), &component("forward"))
        .unwrap();
    let keeper = activate(&mut kernel, vec![spec("keeper", provider)]).unwrap()[0];
    let leaf = activate(
        &mut kernel,
        vec![spec("leaf", caller).bind("dep", BindingTarget::Existing(keeper))],
    )
    .unwrap()[0];
    let response = call(&mut kernel, leaf, "record", b"open-existing").unwrap();
    assert_eq!(response, b"provider:1:open-existing");
    assert_ne!(response, b"open-existing");
    assert_eq!(
        call(&mut kernel, keeper, "count", b"").unwrap(),
        1u32.to_le_bytes()
    );
}

fn expect_failure(manifest: &Path, target: &Path, needles: &[&str]) {
    let output = cargo(manifest, target, "check", &["--locked"]);
    assert!(
        !output.status.success(),
        "expected compile failure for {needles:?}"
    );
    let text = String::from_utf8_lossy(&output.stderr);
    for needle in needles {
        assert!(text.contains(needle), "missing {needle:?} in:\n{text}");
    }
}
