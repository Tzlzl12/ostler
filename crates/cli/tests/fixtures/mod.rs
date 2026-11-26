use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use ostler::{CommandDecl, Manifest, ProvidedCapability};
use serde_json::json;

pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "kernel-cli-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&path).expect("create isolated CLI test directory");
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct BuildLock(File);

impl Drop for BuildLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn crates_directory() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("CLI crate belongs to the repository workspace")
}

fn build_directory() -> PathBuf {
    // Never contend with the outer cargo test process's target lock.
    crates_directory()
        .parent()
        .unwrap()
        .join("target/cli-integration-build")
}

fn build_lock() -> BuildLock {
    let target = build_directory();
    fs::create_dir_all(&target).expect("create nested build directory");
    let lock = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(target.join("build.lock"))
        .expect("open CLI fixture build lock");
    lock.lock().expect("lock CLI fixture build");
    BuildLock(lock)
}

fn build(manifest: &str, extra: &[&str]) {
    let output = Command::new("cargo")
        .current_dir(crates_directory().join("ostler"))
        .env(
            "CARGO_BUILD_JOBS",
            std::env::var_os("CARGO_BUILD_JOBS").unwrap_or_else(|| "1".into()),
        )
        .args(["build", "--locked", "--manifest-path", manifest])
        .args(["--target", "wasm32-unknown-unknown", "--target-dir"])
        .arg(build_directory())
        .args(extra)
        .output()
        .expect("build real CLI guest fixtures");
    assert!(
        output.status.success(),
        "guest build failed:\n{}",
        String::from_utf8_lossy(&output.stderr),
    );
}

pub fn cli(cwd: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kernel"));
    command.current_dir(cwd);
    command.env_remove("RUST_LOG");
    command
}

pub fn output(command: &mut Command) -> Output {
    command.output().expect("run kernel CLI")
}

pub fn with_stdin(command: &mut Command, input: &[u8]) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run kernel CLI with explicit stdin");
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(input)
        .expect("write CLI input");
    child.wait_with_output().expect("wait for kernel CLI")
}

pub fn success(output: &Output) {
    assert_eq!(
        output.status.code(),
        Some(0),
        "operation failed: {}",
        String::from_utf8_lossy(&output.stderr),
    );
}

pub fn failure(output: &Output, code: i32) {
    assert_eq!(
        output.status.code(),
        Some(code),
        "unexpected exit status: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    assert_eq!(output.stdout, b"", "diagnostics must not leak to stdout");
    assert!(
        output
            .stderr
            .iter()
            .all(|byte| !byte.is_ascii_control() || *byte == b'\n'),
        "diagnostics contain unescaped control bytes: {:?}",
        output.stderr,
    );
}

pub fn copy_package(name: &str, directory: &Path) {
    fs::create_dir_all(directory).expect("create package fixture directory");
    let source = crates_directory()
        .join("ostler/examples/packages")
        .join(name);
    for file in ["plugin.wasm", "plugin.toml"] {
        fs::copy(source.join(file), directory.join(file))
            .unwrap_or_else(|error| panic!("copy fixed {name}/{file}: {error}"));
    }
}

pub fn config(
    directory: &Path, packages: &[&str], instances: &[(&str, &str)], root: &str,
    max_payload_bytes: Option<usize>,
) -> PathBuf {
    let index = ostler::build_collection_index(
        directory,
        packages.iter().map(PathBuf::from),
        &ostler::CollectionLimits::default(),
    )
    .expect("build runtime fixture collection");
    fs::write(directory.join("collection.toml"), index).expect("write runtime collection");
    let instances: Vec<_> = instances
        .iter()
        .map(|(name, id)| {
            json!({
                "name": name,
                "package": { "id": id, "version": "0.1.0" },
            })
        })
        .collect();
    let mut document = json!({
        "collections": ["collection.toml"],
        "roots": [root],
        "instances": instances,
    });
    if let Some(limit) = max_payload_bytes {
        document["limits"] = json!({ "max_payload_bytes": limit });
    }
    let path = directory.join("runtime.toml");
    fs::write(
        &path,
        toml::to_string(&document).expect("serialize runtime config"),
    )
    .expect("write runtime config");
    path
}

pub fn call(cwd: &Path, config: &Path, instance: &str, capability: &str, method: &str) -> Command {
    let mut command = cli(cwd);
    command.arg("call").arg("--config").arg(config).args([
        "--instance",
        instance,
        "--capability",
        capability,
        "--method",
        method,
    ]);
    command
}

pub fn uppercase_runtime(directory: &Path, limit: Option<usize>) -> PathBuf {
    copy_package("uppercase", &directory.join("uppercase"));
    config(
        directory,
        &["uppercase"],
        &[("formatter", "example-uppercase")],
        "formatter",
        limit,
    )
}

struct CleanupComponents {
    normal: Vec<u8>,
    stop_error: Vec<u8>,
}

fn fixture_core(stop_error: bool) -> &'static Path {
    static NORMAL: OnceLock<PathBuf> = OnceLock::new();
    static STOP_ERROR: OnceLock<PathBuf> = OnceLock::new();
    let core = if stop_error { &STOP_ERROR } else { &NORMAL };
    core.get_or_init(|| {
        let _lock = build_lock();
        let features: &[&str] = if stop_error {
            &["--lib", "--no-default-features", "--features", "stop-error"]
        } else {
            &["--lib", "--no-default-features"]
        };
        build("tests/fixture/Cargo.toml", features);
        let mut core = fs::read(
            build_directory().join("wasm32-unknown-unknown/debug/kernel_test_fixture.wasm"),
        )
        .expect("read real SDK fixture core");
        // This low-level SDK fixture declares its contract explicitly instead of
        // using author macros. Preserve that declaration through component encoding.
        use wasm_encoder::{Encode, Section};
        let section = wasm_encoder::CustomSection {
            name: "kernel.plugin.manifest.v1".into(),
            data: toml::to_string(&fixture_manifest())
                .unwrap()
                .into_bytes()
                .into(),
        };
        core.push(section.id());
        section.encode(&mut core);
        let path = build_directory().join(if stop_error {
            "stop-error-fixture-core.wasm"
        } else {
            "normal-fixture-core.wasm"
        });
        fs::write(&path, core).expect("write declared SDK fixture core");
        path
    })
}

pub fn package_core() -> &'static Path {
    fixture_core(false)
}

fn cleanup_components() -> &'static CleanupComponents {
    static COMPONENTS: std::sync::LazyLock<CleanupComponents> = std::sync::LazyLock::new(|| {
        let component = |stop_error| {
            let core = fs::read(fixture_core(stop_error)).expect("read declared fixture core");
            wit_component::ComponentEncoder::default()
                .module(&core)
                .expect("decode cleanup fixture")
                .validate(true)
                .encode()
                .expect("componentize cleanup fixture")
        };
        CleanupComponents {
            normal: component(false),
            stop_error: component(true),
        }
    });
    &COMPONENTS
}

fn fixture_manifest() -> Manifest {
    Manifest {
        id: "cleanup-fixture".into(),
        version: "0.1.0".parse().unwrap(),
        provides: [(
            "echo".into(),
            ProvidedCapability {
                version: "1.0.0".parse().unwrap(),
                commands: [("echo".into(), CommandDecl::default())].into(),
            },
        )]
        .into(),
        dependencies: Default::default(),
    }
}

pub fn cleanup_runtime(directory: &Path, stop_error: bool) -> PathBuf {
    let package = directory.join("fixture");
    fs::create_dir(&package).expect("create cleanup fixture package");
    fs::write(
        package.join("plugin.toml"),
        toml::to_string(&fixture_manifest()).unwrap(),
    )
    .unwrap();
    let components = cleanup_components();
    let wasm = if stop_error {
        &components.stop_error
    } else {
        &components.normal
    };
    fs::write(package.join("plugin.wasm"), wasm).unwrap();
    config(
        directory,
        &["fixture"],
        &[("echoer", "cleanup-fixture")],
        "echoer",
        None,
    )
}
