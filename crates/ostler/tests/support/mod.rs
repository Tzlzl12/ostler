#![allow(dead_code)]
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, OnceLock},
};

use ostler::{
    CapabilityDecl, CommandDecl, Dependency, InstanceId, InstanceSpec, Kernel, Manifest,
    ProvidedCapability,
};
use semver::Version;

/// Give hand-authored test components the same embedded declaration as their package.
pub fn component_with_manifest(wasm: &[u8], manifest: &str) -> Vec<u8> {
    use wasm_encoder::ComponentSection;
    let mut bytes = wasm.to_vec();
    let section = wasm_encoder::CustomSection {
        name: "kernel.plugin.manifest.v1".into(),
        data: manifest.as_bytes().into(),
    };
    section.append_to_component(&mut bytes);
    bytes
}

pub fn write_collection(directory: &Path) -> PathBuf {
    let index = ostler::build_collection_index(
        directory,
        [PathBuf::from(".")],
        &ostler::CollectionLimits::default(),
    )
    .expect("build fixture collection");
    let path = directory.join("collection.toml");
    fs::write(&path, index).expect("write fixture collection");
    path
}

/// Invalid-manifest and invalid-component fixtures intentionally remain invalid.
/// Valid directory fixtures also expose a deployment index for configure tests.
pub fn write_package(directory: &Path, manifest: &str, wasm: &[u8]) {
    fs::create_dir_all(directory).expect("create package directory");
    fs::write(directory.join("plugin.toml"), manifest).expect("write manifest");
    let indexed = Manifest::parse(manifest).is_ok()
        && wasm.starts_with(b"\0asm\x0d\0\x01\0");
    let bytes = if indexed {
        component_with_manifest(wasm, manifest)
    } else {
        wasm.to_vec()
    };
    fs::write(directory.join("plugin.wasm"), bytes).expect("write component");
    if indexed {
        write_collection(directory);
    }
}

struct BuildLock(fs::File);

impl Drop for BuildLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Nested builds inherit the runner's budget; direct test runs default to one job.
pub fn cargo_command() -> Command {
    let mut command = Command::new("cargo");
    command.env(
        "CARGO_BUILD_JOBS",
        std::env::var_os("CARGO_BUILD_JOBS").unwrap_or_else(|| "1".into()),
    );
    command
}

pub fn component(feature: &str) -> Vec<u8> {
    let key = feature_key(feature);
    if let Some(bytes) = cached(&key) {
        return bytes;
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let target_dir = root.join("tests/fixture/target");
    fs::create_dir_all(&target_dir).expect("fixture target");
    let lock_file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(target_dir.join("build.lock"))
        .expect("fixture build lock");
    lock_file.lock().expect("lock fixture build");
    let _lock = BuildLock(lock_file);
    if let Some(bytes) = cached(&key) {
        return bytes;
    }
    let mut command = cargo_command();
    command.current_dir(root.join("tests/fixture"));
    command.args([
        "build",
        "--locked",
        "--target-dir",
        target_dir.to_str().expect("target dir"),
        "--target",
        "wasm32-unknown-unknown",
        "--lib",
        "--no-default-features",
    ]);
    if key != "base" {
        let features = key.replace('_', ",");
        command.args(["--features", &features]);
    }
    let output = command.output().expect("build fixture");
    assert!(
        output.status.success(),
        "fixture build failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let wasm = target_dir.join("wasm32-unknown-unknown/debug/kernel_test_fixture.wasm");
    let module = fs::read(&wasm).unwrap_or_else(|_| panic!("fixture wasm {}", wasm.display()));
    let encoded = wit_component::ComponentEncoder::default()
        .module(&module)
        .expect("component module")
        .validate(true)
        .encode()
        .expect("component encode");
    cache()
        .lock()
        .expect("component cache")
        .insert(key, encoded.clone());
    encoded
}

pub fn cap(name: &str, version: &str) -> CapabilityDecl {
    CapabilityDecl {
        name: name.into(),
        version: Version::parse(version).unwrap(),
    }
}

/// Explicit fixture command table. `dependencies` is the allowed alias upper bound
/// for every listed method, not an inferred call graph.
pub fn fixture_capability(version: &str, dependencies: &[&str]) -> ProvidedCapability {
    const METHODS: &[&str] = &[
        "panic",
        "trap-after",
        "burn",
        "burn-then-call",
        "resolve-alias",
        "x",
        "hold",
        "drop-held",
        "log",
        "count",
        "record",
        "local-record",
        "large",
        "large-error",
        "remote-size",
        "application-error",
        "echo",
        "memory-size",
        "memory-grow",
        "call-two",
        "call-other",
        "use-held",
        "run",
    ];
    let dependencies: Vec<String> = dependencies
        .iter()
        .map(|alias| (*alias).to_owned())
        .collect();
    let mut commands = BTreeMap::new();
    for method in METHODS {
        commands.insert(
            (*method).to_owned(),
            CommandDecl {
                dependencies: dependencies.clone(),
            },
        );
    }
    ProvidedCapability {
        version: Version::parse(version).unwrap(),
        commands,
    }
}

pub fn provider_manifest(name: &str) -> Manifest {
    Manifest {
        id: name.into(),
        version: Version::new(1, 0, 0),
        provides: [("echo".into(), fixture_capability("1.0.0", &[]))].into(),
        dependencies: BTreeMap::new(),
    }
}

pub fn consumer_manifest(name: &str, optional: bool) -> Manifest {
    Manifest {
        id: name.into(),
        version: Version::new(1, 0, 0),
        provides: [("echo".into(), fixture_capability("1.0.0", &["dep"]))].into(),
        dependencies: [(
            "dep".into(),
            Dependency {
                id: "echo".into(),
                version: Version::new(1, 0, 0),
                optional,
            },
        )]
        .into(),
    }
}

pub fn spec(name: &str, artifact: ostler::ArtifactId) -> InstanceSpec {
    InstanceSpec::new(name, artifact)
}

pub async fn wait<T>(kernel: &mut Kernel, op: ostler::Operation<T>) -> ostler::Result<T> {
    futures::join!(kernel.drive(), op.wait()).1
}

pub fn activate(k: &mut Kernel, specs: Vec<InstanceSpec>) -> ostler::Result<Vec<InstanceId>> {
    let op = k.activate(specs)?;
    futures::executor::block_on(wait(k, op))
}

pub fn stop(k: &mut Kernel, id: InstanceId) -> ostler::Result<()> {
    let op = k.stop(id)?;
    futures::executor::block_on(wait(k, op))
}

pub fn call(
    k: &mut Kernel, id: InstanceId, method: &str, payload: &[u8],
) -> ostler::Result<Vec<u8>> {
    let handle = k.capability(id, "echo")?;
    let op = k.submit(&handle, method, payload.to_vec())?;
    futures::executor::block_on(wait(k, op))
}

pub fn poll_until(
    kernel: &mut Kernel, mut ready: impl FnMut(&mut Kernel) -> bool, bound: usize,
) -> bool {
    let waker = futures::task::noop_waker();
    let mut context = std::task::Context::from_waker(&waker);
    for _ in 0..bound {
        let _ = kernel.poll(&mut context);
        if ready(kernel) {
            return true;
        }
    }
    ready(kernel)
}

fn cache() -> &'static Mutex<HashMap<String, Vec<u8>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Vec<u8>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached(key: &str) -> Option<Vec<u8>> {
    cache().lock().expect("component cache").get(key).cloned()
}

fn feature_key(feature: &str) -> String {
    let mut parts: Vec<_> = feature.split(',').filter(|part| !part.is_empty()).collect();
    parts.sort_unstable();
    if parts.is_empty() {
        "base".into()
    } else {
        parts.join("_")
    }
}
