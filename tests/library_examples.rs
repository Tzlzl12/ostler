mod support;

use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

use futures::executor::block_on;
use ostler::{BindingTarget, Error, InstanceSpec, Kernel, Limits, Manifest, Phase, Termination};

struct ExampleArtifacts {
    components: PathBuf,
    uppercase_core: PathBuf,
    greeter_core: PathBuf,
    minimal: PathBuf,
    interaction: PathBuf,
    componentize: PathBuf,
}

struct BuildLock(File);

impl Drop for BuildLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn artifacts() -> &'static ExampleArtifacts {
    static ARTIFACTS: OnceLock<ExampleArtifacts> = OnceLock::new();
    ARTIFACTS.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        // Nested so this build does not take the outer `cargo test` target lock.
        let target = target_dir(&root).join("library-examples-build");
        fs::create_dir_all(&target).expect("create target directory");
        let lock_path = target.join("library-examples.lock");
        let lock_file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(lock_path)
            .expect("open example build lock");
        lock_file.lock().expect("lock example build");
        let _lock = BuildLock(lock_file);

        run_cargo(
            &root,
            [
                "build",
                "--manifest-path",
                "examples/plugins/Cargo.toml",
                "--target",
                "wasm32-unknown-unknown",
                "--locked",
                "--target-dir",
                target.to_str().expect("target path"),
            ],
        );
        run_cargo(
            &root,
            [
                "build",
                "--examples",
                "--features",
                "packaging",
                "--locked",
                "--target-dir",
                target.to_str().unwrap(),
            ],
        );

        let core_dir = target.join("wasm32-unknown-unknown/debug");
        let components = target.join("library-example-components");
        fs::create_dir_all(&components).expect("create component directory");
        let componentize = example_bin(&target, "componentize");
        let uppercase_core = core_dir.join("example_uppercase.wasm");
        let greeter_core = core_dir.join("example_greeter.wasm");
        let uppercase_component = components.join("uppercase");
        let greeter_component = components.join("greeter");
        run(&componentize, [&uppercase_core, &uppercase_component]);
        run(&componentize, [&greeter_core, &greeter_component]);

        ExampleArtifacts {
            components,
            uppercase_core,
            greeter_core,
            minimal: example_bin(&target, "minimal"),
            interaction: example_bin(&target, "interaction"),
            componentize,
        }
    })
}

fn target_dir(root: &Path) -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .map(|path| {
            if path.is_absolute() {
                path
            } else {
                root.join(path)
            }
        })
        .unwrap_or_else(|| root.join("target"))
}

fn example_bin(target: &Path, name: &str) -> PathBuf {
    target
        .join("debug/examples")
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

fn run_cargo<const N: usize>(root: &Path, args: [&str; N]) {
    let output = support::cargo_command()
        .current_dir(root)
        .args(args)
        .output()
        .expect("run cargo");
    assert!(
        output.status.success(),
        "cargo {:?} failed:\n{}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run<const N: usize>(program: &Path, args: [&Path; N]) {
    let output = Command::new(program)
        .args(args)
        .output()
        .unwrap_or_else(|error| panic!("run {}: {error}", program.display()));
    assert!(
        output.status.success(),
        "{} {:?} failed:\n{}",
        program.display(),
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn wait<T>(kernel: &mut Kernel, operation: ostler::Operation<T>) -> ostler::Result<T> {
    block_on(async { futures::join!(kernel.drive(), operation.wait()).1 })
}

fn component(path: &Path) -> Vec<u8> {
    fs::read(path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

fn install_uppercase(kernel: &mut Kernel) -> ostler::ArtifactId {
    install_example(kernel, "uppercase")
}

fn install_greeter(kernel: &mut Kernel) -> ostler::ArtifactId {
    install_example(kernel, "greeter")
}

fn install_example(kernel: &mut Kernel, name: &str) -> ostler::ArtifactId {
    let component = component(&artifacts().components.join(name).join("plugin.wasm"));
    let manifest = Manifest::from_wasm(&component).unwrap();
    kernel.install(manifest, &component).unwrap()
}

fn activate(
    kernel: &mut Kernel, specs: Vec<InstanceSpec>,
) -> ostler::Result<Vec<ostler::InstanceId>> {
    let operation = kernel.activate(specs)?;
    wait(kernel, operation)
}

fn stop(kernel: &mut Kernel, id: ostler::InstanceId) -> ostler::Result<()> {
    let operation = kernel.stop(id)?;
    wait(kernel, operation)
}

#[test]
fn examples_build_components_and_print_the_documented_stdout() {
    let built = artifacts();
    let minimal = Command::new(&built.minimal)
        .arg(built.components.join("uppercase"))
        .output()
        .expect("run minimal");
    assert!(
        minimal.status.success(),
        "minimal stderr: {}",
        String::from_utf8_lossy(&minimal.stderr)
    );
    assert_eq!(minimal.stdout, b"HELLO\n");
    assert!(
        minimal.stderr.is_empty(),
        "minimal logged to stdout: {:?}",
        minimal.stderr
    );

    let runtime =
        target_dir(Path::new(env!("CARGO_MANIFEST_DIR"))).join("interaction-runtime-tests");
    let _ = fs::remove_dir_all(&runtime);
    let greeter = runtime.join("pkgs/greeter");
    let upper = runtime.join("pkgs/upper");
    run(&built.componentize, [&built.greeter_core, &greeter]);
    run(&built.componentize, [&built.uppercase_core, &upper]);
    let cfg = runtime.join("cfg");
    fs::create_dir_all(&cfg).unwrap();
    fs::write(
        cfg.join("auto.toml"),
        "collections = [\"../pkgs/greeter/collection.toml\", \"../pkgs/upper/collection.toml\"]\n\
roots = [\"front-door\"]\n\
\n\
[[instances]]\n\
name = \"front-door\"\n\
package = { id = \"example-greeter\", version = \"0.1.0\" }\n\
\n\
[[instances]]\n\
name = \"case-fold\"\n\
package = { id = \"example-uppercase\", version = \"0.1.0\" }\n",
    )
    .unwrap();
    fs::write(
        cfg.join("explicit.toml"),
        "collections = [\"../pkgs/greeter/collection.toml\", \"../pkgs/upper/collection.toml\"]\n\
roots = [\"entry\"]\n\
\n\
[[instances]]\n\
name = \"entry\"\n\
package = { id = \"example-greeter\", version = \"0.1.0\" }\n\
bindings = { \"uppercase\" = \"shout\" }\n\
\n\
[[instances]]\n\
name = \"shout\"\n\
package = { id = \"example-uppercase\", version = \"0.1.0\" }\n",
    )
    .unwrap();
    let cwd = runtime.join("unrelated-cwd");
    fs::create_dir_all(&cwd).unwrap();
    fs::write(
        cfg.join("above-old-cap.toml"),
        "collections = [\"../pkgs/greeter/collection.toml\", \"../pkgs/upper/collection.toml\"]\n\
roots = [\"entry\"]\n\
[limits]\n\
max_instances = 129\n\
queue_capacity = 65\n\
call_timeout_ms = 10001\n\
max_payload_bytes = 131073\n\
memory_bytes = 16777217\n\
max_history = 257\n\
\n\
[[instances]]\n\
name = \"entry\"\n\
package = { id = \"example-greeter\", version = \"0.1.0\" }\n\
bindings = { \"uppercase\" = \"shout\" }\n\
\n\
[[instances]]\n\
name = \"shout\"\n\
package = { id = \"example-uppercase\", version = \"0.1.0\" }\n",
    )
    .unwrap();
    for (config, instance) in [
        ("auto.toml", "front-door"),
        ("explicit.toml", "entry"),
        ("above-old-cap.toml", "entry"),
    ] {
        let output = Command::new(&built.interaction)
            .current_dir(&cwd)
            .arg(Path::new("..").join("cfg").join(config))
            .args([instance, "example:greeter", "greet", "ADA"])
            .output()
            .expect("run interaction");
        assert!(
            output.status.success(),
            "interaction {instance} stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.stdout, b"Hello, ADA!\n");
        assert!(
            output.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let legacy = Command::new(&built.interaction)
        .arg(&built.components)
        .output()
        .expect("run legacy interaction");
    assert!(
        !legacy.status.success(),
        "old single-directory argument must fail"
    );
    assert!(
        !legacy.stdout.windows(5).any(|window| window == b"Hello"),
        "legacy stdout {}",
        String::from_utf8_lossy(&legacy.stdout)
    );
}

#[test]
fn componentize_requires_exactly_two_paths_and_rejects_bad_input_without_output() {
    let built = artifacts();
    let missing = Command::new(&built.componentize)
        .output()
        .expect("run componentize");
    assert!(!missing.status.success());

    let root = target_dir(Path::new(env!("CARGO_MANIFEST_DIR"))).join("componentize-tests");
    fs::create_dir_all(&root).unwrap();
    let bad_core = root.join("not-a-core-module.wasm");
    fs::write(&bad_core, b"not a wasm core module").unwrap();
    let bad_output = root.join("bad-package");
    let bad = Command::new(&built.componentize)
        .arg(&bad_core)
        .arg(&bad_output)
        .output()
        .expect("run bad componentize");
    assert!(!bad.status.success());
    assert!(!bad_output.exists());

    let blocked = root.join("output-is-file");
    fs::write(&blocked, b"not a directory").unwrap();
    let unwritable = Command::new(&built.componentize)
        .arg(&built.uppercase_core)
        .arg(&blocked)
        .output()
        .expect("run componentize with unwritable output");
    assert!(!unwritable.status.success());
    assert_eq!(fs::read(&blocked).unwrap(), b"not a directory");

    let extra = Command::new(&built.componentize)
        .args(["one.wasm", "two.wasm", "three.wasm"])
        .output()
        .expect("run componentize with extra argument");
    assert!(!extra.status.success());
}

#[test]
fn uppercase_unicode_and_guest_business_errors_cross_the_real_component_boundary() {
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let artifact = install_uppercase(&mut kernel);
    let id = activate(&mut kernel, vec![InstanceSpec::new("uppercase", artifact)]).unwrap()[0];
    let capability = kernel.capability(id, "example:uppercase").unwrap();

    let call = kernel
        .submit(
            &capability,
            "convert",
            "Straße Καλημέρα".as_bytes().to_vec(),
        )
        .unwrap();
    assert_eq!(
        wait(&mut kernel, call).unwrap(),
        "STRASSE ΚΑΛΗΜΈΡΑ".as_bytes()
    );

    let invalid = kernel
        .submit(&capability, "convert", vec![0xff, 0xfe])
        .unwrap();
    assert!(matches!(
        wait(&mut kernel, invalid),
        Err(Error::Application(_))
    ));
    assert!(matches!(
        kernel.submit(&capability, "unknown", b"hello".to_vec()),
        Err(Error::UnknownCommand { capability, method })
            if capability == "example:uppercase" && method == "unknown"
    ));
    stop(&mut kernel, id).unwrap();
}

#[test]
fn greeter_requires_binding_and_delegates_under_the_nested_call_budget() {
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let greeter = install_greeter(&mut kernel);
    let missing = activate(&mut kernel, vec![InstanceSpec::new("greeter", greeter)]).unwrap_err();
    assert!(matches!(
        missing,
        Error::MissingDependency { instance, alias }
            if instance == "greeter" && alias == "uppercase"
    ));

    let mut kernel = Kernel::new(Limits {
        max_nested_calls: 0,
        ..Limits::default()
    })
    .unwrap();
    let uppercase = install_uppercase(&mut kernel);
    let greeter = install_greeter(&mut kernel);
    let ids = activate(
        &mut kernel,
        vec![
            InstanceSpec::new("greeter", greeter)
                .bind("uppercase", BindingTarget::Batch("uppercase".into())),
            InstanceSpec::new("uppercase", uppercase),
        ],
    )
    .unwrap();
    let greeter_id = ids[0];
    let direct = kernel
        .submit(
            &kernel.capability(ids[1], "example:uppercase").unwrap(),
            "convert",
            b"Ada".to_vec(),
        )
        .unwrap();
    assert_eq!(wait(&mut kernel, direct).unwrap(), b"ADA");
    let call = kernel
        .submit(
            &kernel.capability(greeter_id, "example:greeter").unwrap(),
            "greet",
            b"Ada".to_vec(),
        )
        .unwrap();
    assert!(matches!(
        wait(&mut kernel, call),
        Err(Error::ResourceLimit(_))
    ));
    assert_eq!(stop(&mut kernel, greeter_id), Ok(()));
    assert_eq!(stop(&mut kernel, ids[1]), Ok(()));
}

#[test]
fn failed_interaction_call_still_stops_consumer_before_provider_and_releases_resources() {
    let mut kernel = Kernel::new(Limits {
        max_nested_calls: 0,
        ..Limits::default()
    })
    .unwrap();
    let uppercase = install_uppercase(&mut kernel);
    let greeter = install_greeter(&mut kernel);
    let ids = activate(
        &mut kernel,
        vec![
            InstanceSpec::new("greeter", greeter)
                .bind("uppercase", BindingTarget::Batch("uppercase".into())),
            InstanceSpec::new("uppercase", uppercase),
        ],
    )
    .unwrap();
    let greeter_capability = kernel.capability(ids[0], "example:greeter").unwrap();
    let call = kernel
        .submit(&greeter_capability, "greet", b"Ada".to_vec())
        .unwrap();
    assert!(matches!(
        wait(&mut kernel, call),
        Err(Error::ResourceLimit(_))
    ));
    assert!(stop(&mut kernel, ids[0]).is_ok());
    assert!(stop(&mut kernel, ids[1]).is_ok());
    for id in ids {
        let snapshot = kernel.snapshot(id).unwrap();
        assert_eq!(snapshot.phase, Phase::Ended);
        assert_eq!(snapshot.termination, Some(Termination::Clean));
        assert_eq!(snapshot.resource_handles, 0);
    }
}

#[test]
fn greeter_unknown_method_is_rejected_before_the_guest() {
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let uppercase = install_uppercase(&mut kernel);
    let greeter = install_greeter(&mut kernel);
    let ids = activate(
        &mut kernel,
        vec![
            InstanceSpec::new("greeter", greeter)
                .bind("uppercase", BindingTarget::Batch("uppercase".into())),
            InstanceSpec::new("uppercase", uppercase),
        ],
    )
    .unwrap();
    let greeter_capability = kernel.capability(ids[0], "example:greeter").unwrap();
    assert!(matches!(
        kernel.submit(&greeter_capability, "unknown", b"Ada".to_vec()),
        Err(Error::UnknownCommand { capability, method })
            if capability == "example:greeter" && method == "unknown"
    ));
    stop(&mut kernel, ids[0]).unwrap();
    stop(&mut kernel, ids[1]).unwrap();
}

#[test]
fn interaction_rejects_illegal_limit_documents_without_a_guest_response() {
    let built = artifacts();
    let runtime =
        target_dir(Path::new(env!("CARGO_MANIFEST_DIR"))).join("interaction-limit-rejection");
    let _ = fs::remove_dir_all(&runtime);
    let cfg = runtime.join("cfg");
    fs::create_dir_all(&cfg).unwrap();
    let cases = [
        (
            "zero.toml",
            "[limits]\nmax_instances = 0\n",
            "max_instances",
        ),
        (
            "unknown.toml",
            "[limits]\nnot_a_limit = 1\n",
            "unknown field",
        ),
        (
            "type.toml",
            "[limits]\nmax_instances = \"129\"\n",
            "invalid type",
        ),
        (
            "overflow.toml",
            "[limits]\nmax_instances = 18446744073709551616\n",
            "18446744073709551616",
        ),
    ];
    for (name, text, marker) in cases {
        let path = cfg.join(name);
        fs::write(&path, text).unwrap();
        let output = Command::new(&built.interaction)
            .arg(&path)
            .args(["unused", "unused", "unused"])
            .output()
            .unwrap_or_else(|error| panic!("run interaction {name}: {error}"));
        assert!(!output.status.success(), "{name} must be rejected");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(marker),
            "{name} stderr should mention {marker}, got {stderr}"
        );
        assert!(
            output.stdout.is_empty(),
            "{name} must not print a guest response: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}

#[test]
fn example_manifests_are_derived_from_rust_artifacts_without_source_toml() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let built = artifacts();
    for name in ["uppercase", "greeter"] {
        let embedded =
            Manifest::from_wasm(&component(&built.components.join(name).join("plugin.wasm")))
                .unwrap();
        let generated = Manifest::parse(
            &fs::read_to_string(built.components.join(name).join("plugin.toml")).unwrap(),
        )
        .unwrap();
        assert_eq!(generated, embedded);
        let cargo: toml::Value = toml::from_str(
            &fs::read_to_string(root.join(format!("examples/plugins/{name}/Cargo.toml"))).unwrap(),
        )
        .unwrap();
        assert_eq!(generated.id, cargo["package"]["name"].as_str().unwrap());
        assert_eq!(
            generated.version.to_string(),
            cargo["package"]["version"].as_str().unwrap()
        );
        if name == "greeter" {
            assert_eq!(generated.dependencies.len(), 1);
            assert_eq!(generated.dependencies["uppercase"].id, "example:uppercase");
            assert_eq!(
                generated.provides["example:greeter"].commands["greet"].dependencies,
                ["uppercase"],
            );
        } else {
            assert!(generated.dependencies.is_empty());
        }
    }
}

#[test]
fn packaging_rejects_a_core_without_generated_contract_instead_of_falling_back() {
    let built = artifacts();
    let dir = target_dir(Path::new(env!("CARGO_MANIFEST_DIR"))).join("componentize-no-contract");
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("bare.wasm");
    let output = dir.join("missing-package");
    fs::write(&input, wat::parse_str("(module)").unwrap()).unwrap();
    let result = Command::new(&built.componentize)
        .arg(input)
        .arg(&output)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(!output.exists());
}

#[cfg(feature = "packaging")]
#[test]
fn component_size_rejection_preserves_an_existing_package() {
    let built = artifacts();
    let output = target_dir(Path::new(env!("CARGO_MANIFEST_DIR"))).join("packaging-size-limit");
    fs::create_dir_all(&output).unwrap();
    let original_component = b"previous component";
    let original_manifest = b"previous manifest";
    fs::write(output.join("plugin.wasm"), original_component).unwrap();
    fs::write(output.join("plugin.toml"), original_manifest).unwrap();
    let packager = ostler::PluginPackager {
        max_component_bytes: 1,
    };
    assert!(matches!(
        packager.package(&built.uppercase_core, &output),
        Err(ostler::PackagingError::ComponentTooLarge { limit: 1, actual }) if actual > 1
    ));
    assert_eq!(
        fs::read(output.join("plugin.wasm")).unwrap(),
        original_component
    );
    assert_eq!(
        fs::read(output.join("plugin.toml")).unwrap(),
        original_manifest
    );
}
