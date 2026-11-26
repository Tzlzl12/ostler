mod support;

use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    process::Command,
    sync::LazyLock,
};

use futures::executor::block_on;
use ostler::{BindingTarget, Error, InstanceSpec, Kernel, Limits, Manifest, Phase, Termination};

struct ExampleBinaries {
    minimal: PathBuf,
    interaction: PathBuf,
    profiler: PathBuf,
}

struct BuildLock(File);

impl Drop for BuildLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn binaries() -> &'static ExampleBinaries {
    static BINARIES: LazyLock<ExampleBinaries> = LazyLock::new(|| {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        // Nested so this build does not take the outer `cargo test` target lock.
        let target = target_dir().join("library-examples-build");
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
                "--example",
                "minimal",
                "--example",
                "interaction",
                "--example",
                "profiler",
                "--locked",
                "--target-dir",
                target.to_str().unwrap(),
            ],
        );

        ExampleBinaries {
            minimal: example_bin(&target, "minimal"),
            interaction: example_bin(&target, "interaction"),
            profiler: example_bin(&target, "profiler"),
        }
    });
    &BINARIES
}

fn target_dir() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = root.parent().unwrap().parent().unwrap();
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .map(|path| {
            if path.is_absolute() {
                path
            } else {
                workspace.join(path)
            }
        })
        .unwrap_or_else(|| workspace.join("target"))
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

fn packages() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/packages")
}

fn copy_package(name: &str, destination: &Path) {
    fs::create_dir_all(destination).expect("create package copy directory");
    for file in ["plugin.wasm", "plugin.toml"] {
        fs::copy(packages().join(name).join(file), destination.join(file))
            .unwrap_or_else(|error| panic!("copy fixed {name}/{file}: {error}"));
    }
    support::write_collection(destination);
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
    let component = component(&packages().join(name).join("plugin.wasm"));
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
fn examples_load_fixed_packages_and_print_the_documented_stdout() {
    let built = binaries();
    let minimal = Command::new(&built.minimal)
        .arg(packages().join("uppercase"))
        .output()
        .expect("run minimal");
    assert!(
        minimal.status.success(),
        "minimal stderr: {}",
        String::from_utf8_lossy(&minimal.stderr)
    );
    assert_eq!(minimal.stdout, b"HELLO\n");

    let runtime = target_dir().join("interaction-runtime-tests");
    let _ = fs::remove_dir_all(&runtime);
    let greeter = runtime.join("pkgs/greeter");
    let upper = runtime.join("pkgs/upper");
    copy_package("greeter", &greeter);
    copy_package("uppercase", &upper);
    let cfg = runtime.join("cfg");
    fs::create_dir_all(&cfg).unwrap();
    fs::write(
        cfg.join("auto.toml"),
        "collections = [\"../pkgs/greeter/collection.toml\", \"../pkgs/upper/collection.toml\"]\n\
roots = [\"front-door\"]\n\
\n\
[[instances]]\n\
name = \"front-door\"\n\
package = { id = \"example:greeter\", version = \"0.1.0\" }\n\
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
package = { id = \"example:greeter\", version = \"0.1.0\" }\n\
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
package = { id = \"example:greeter\", version = \"0.1.0\" }\n\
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
    }
    let default = Command::new(&built.interaction)
        .current_dir(&cwd)
        .output()
        .expect("run interaction with the fixed default runtime");
    assert!(
        default.status.success(),
        "default interaction stderr: {}",
        String::from_utf8_lossy(&default.stderr)
    );
    assert_eq!(default.stdout, b"Hello, ADA!\n");
}

#[test]
fn examples_reject_whitespace_in_log_directives_before_guest_execution() {
    let built = binaries();
    for binary in [&built.interaction, &built.profiler] {
        for filter in [" é=debug", "off, é=debug"] {
            let output = Command::new(binary)
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .env("RUST_LOG", filter)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(1), "{binary:?}: {output:?}");
            assert!(output.stdout.is_empty());
            assert!(String::from_utf8_lossy(&output.stderr).contains("invalid RUST_LOG"));
        }
    }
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
    let built = binaries();
    let runtime = target_dir().join("interaction-limit-rejection");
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
fn fixed_package_manifests_match_the_embedded_author_contracts() {
    for (name, id) in [
        ("uppercase", "example-uppercase"),
        ("greeter", "example:greeter"),
    ] {
        let embedded =
            Manifest::from_wasm(&component(&packages().join(name).join("plugin.wasm"))).unwrap();
        let generated = Manifest::parse(
            &fs::read_to_string(packages().join(name).join("plugin.toml")).unwrap(),
        )
        .unwrap();
        assert_eq!(generated, embedded);
        assert_eq!(generated.id, id);
        assert_eq!(generated.version.to_string(), "0.1.0");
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

#[cfg(feature = "packaging")]
#[test]
fn packaging_rejects_a_core_without_generated_contract_instead_of_falling_back() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("bare.wasm");
    let output = dir.path().join("missing-package");
    fs::write(&input, wat::parse_str("(module)").unwrap()).unwrap();
    assert!(matches!(
        ostler::PluginPackager::default().package(&input, &output),
        Err(ostler::PackagingError::Metadata(Error::InvalidManifest(_)))
    ));
    assert!(!output.exists());
}

#[cfg(feature = "packaging")]
fn packaging_core(directory: &Path) -> (PathBuf, Manifest) {
    let manifest = Manifest::parse("id = \"packaging-fixture\"\nversion = \"0.1.0\"\n").unwrap();
    let text = toml::to_string(&manifest).unwrap();
    let core = wat::parse_str(format!(
        "(module (@custom \"kernel.plugin.manifest.v1\" {text:?}))"
    ))
    .unwrap();
    let input = directory.join("metadata-only-core.wasm");
    fs::write(&input, core).unwrap();
    (input, manifest)
}

#[cfg(feature = "packaging")]
#[test]
fn packaging_preserves_metadata_and_reports_output_io_errors() {
    let directory = tempfile::tempdir().unwrap();
    let (input, manifest) = packaging_core(directory.path());
    let output = directory.path().join("nested/package");
    ostler::PluginPackager::default()
        .package(&input, &output)
        .unwrap();
    assert_eq!(
        Manifest::parse(&fs::read_to_string(output.join("plugin.toml")).unwrap()).unwrap(),
        manifest
    );
    assert_eq!(
        Manifest::from_wasm(&fs::read(output.join("plugin.wasm")).unwrap()).unwrap(),
        manifest
    );
    // Encoding and metadata preservation do not prove this core implements the runtime ABI.
    let blocked = directory.path().join("output-is-file");
    fs::write(&blocked, b"not a directory").unwrap();
    assert!(matches!(
        ostler::PluginPackager::default().package(&input, blocked.join("child")),
        Err(ostler::PackagingError::Io { .. })
    ));
    assert_eq!(fs::read(blocked).unwrap(), b"not a directory");
}

#[cfg(feature = "packaging")]
#[test]
fn packaging_size_rejection_does_not_create_output_parents() {
    let directory = tempfile::tempdir().unwrap();
    let (input, _) = packaging_core(directory.path());
    let parent = directory.path().join("new-parent");
    let output = parent.join("package");
    let packager = ostler::PluginPackager {
        max_component_bytes: 1,
    };
    assert!(matches!(
        packager.package(&input, &output),
        Err(ostler::PackagingError::ComponentTooLarge { limit: 1, actual }) if actual > 1
    ));
    assert!(!parent.exists());
}

#[cfg(feature = "packaging")]
#[test]
fn packaging_rejects_existing_packages_and_other_targets_without_modifying_them() {
    let root = tempfile::tempdir().unwrap();
    let (input, _) = packaging_core(root.path());
    let packager = ostler::PluginPackager::default();
    let package = root.path().join("package");
    packager.package(&input, &package).unwrap();
    fs::write(package.join("unrelated"), b"keep").unwrap();
    let old_component = fs::read(package.join("plugin.wasm")).unwrap();
    let old_manifest = fs::read(package.join("plugin.toml")).unwrap();
    let empty = root.path().join("empty");
    fs::create_dir(&empty).unwrap();
    let file = root.path().join("file");
    fs::write(&file, b"keep file").unwrap();
    let targets = vec![package.clone(), empty.clone(), file.clone()];
    #[cfg(unix)]
    let targets = {
        let mut targets = targets;
        for (name, target) in [
            ("link", &package),
            ("dangling", &root.path().join("absent")),
        ] {
            let link = root.path().join(name);
            std::os::unix::fs::symlink(target, &link).unwrap();
            targets.push(link);
        }
        targets
    };
    for target in targets {
        let error = packager.package(&input, &target).unwrap_err();
        assert!(matches!(
            error,
            ostler::PackagingError::TargetExists { path, source }
                if path == target && source.kind() == std::io::ErrorKind::AlreadyExists
        ));
    }
    assert_eq!(
        fs::read(package.join("plugin.wasm")).unwrap(),
        old_component
    );
    assert_eq!(fs::read(package.join("plugin.toml")).unwrap(), old_manifest);
    assert_eq!(fs::read(package.join("unrelated")).unwrap(), b"keep");
    assert!(fs::read_dir(empty).unwrap().next().is_none());
    assert_eq!(fs::read(file).unwrap(), b"keep file");
    #[cfg(unix)]
    {
        assert_eq!(fs::read_link(root.path().join("link")).unwrap(), package);
        assert_eq!(
            fs::read_link(root.path().join("dangling")).unwrap(),
            root.path().join("absent")
        );
    }
}

#[cfg(feature = "packaging")]
#[test]
fn packaging_encoding_rejection_does_not_create_output() {
    let root = tempfile::tempdir().unwrap();
    let (input, manifest) = packaging_core(root.path());
    let text = toml::to_string(&manifest).unwrap();
    let invalid_core = wat::parse_str(format!(
        "(module (@custom \"kernel.plugin.manifest.v1\" {text:?}) \
         (func (result i32) i64.const 0))"
    ))
    .unwrap();
    fs::write(&input, invalid_core).unwrap();
    let parent = root.path().join("uncreated");
    assert!(matches!(
        ostler::PluginPackager::default().package(&input, parent.join("package")),
        Err(ostler::PackagingError::Component(_))
    ));
    assert!(!parent.exists());
}
