use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use futures::executor::block_on;
use kernel::{BindingTarget, InstanceSpec, Kernel, Limits, Manifest};

// The same state exposes two run methods. Aliases, bodies, and cfg remain real
// Rust; clients come from a different crate, not proc-macro registration state.
const SOURCE: &str = r#"
use kernel_sdk::CallError;
#[kernel_sdk::interface(id="test:left", version="1.0.0")]
pub trait Left {
    fn run(&self, payload: &[u8]) -> Result<Vec<u8>, CallError>;
    #[cfg(any())]
    fn hidden(&self, payload: &[u8]) -> Result<Vec<u8>, CallError>;
}
#[kernel_sdk::interface(id="test:right", version="2.0.0")]
pub trait Right { fn run(&self, payload: &[u8]) -> Result<Vec<u8>, CallError>; }

#[cfg(not(feature="provider"))]
#[kernel_sdk::plugin(id="test.consumer", version="9.0.0", state=State)]
mod consumer {
    #[derive(Default)] struct State { calls: usize }
    #[export]
    mod first {
        use super::State;
        use kernel_sdk::CallError;
        #[provide] type Api = crate::LeftClient;
        #[require] type A = example_contracts::UppercaseClient;
        #[require] type B = example_contracts::UppercaseClient;
        #[cfg(any())]
        #[require] type Never = nonexistent::Client;
        impl State {
            fn run(&mut self, a: A, b: B, payload: &[u8]) -> Result<Vec<u8>, CallError> {
                self.calls += 1;
                let mut result = a.convert(payload)?;
                result.push(b'|');
                result.extend(b.convert(payload)?);
                Ok(result)
            }
            #[cfg(any())]
            fn hidden(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError> { Ok(payload.to_vec()) }
        }
    }
    #[export]
    mod second {
        use super::State;
        use kernel_sdk::CallError;
        #[provide] type Api = crate::RightClient;
        #[require] type A = example_contracts::UppercaseClient;
        impl State {
            fn run(&mut self, a: A, payload: &[u8]) -> Result<Vec<u8>, CallError> {
                self.calls += 1;
                a.convert(payload)
            }
        }
    }
    #[cfg(any())]
    #[export]
    mod disabled {
        use super::State;
        #[provide] type Api = nonexistent::Client;
        impl State {
            fn run(&mut self, payload: &[u8]) -> Result<Vec<u8>, kernel_sdk::CallError> { Ok(payload.to_vec()) }
        }
    }
}

#[cfg(feature="provider")]
#[kernel_sdk::plugin(id="test.provider", version="1.0.0", state=State)]
mod provider {
    #[derive(Default)] struct State { calls: usize }
    #[export]
    mod commands {
        use super::State;
        #[provide] type Api = example_contracts::UppercaseClient;
        impl State {
            fn convert(&mut self, mut payload: &[u8]) -> Result<Vec<u8>, kernel_sdk::CallError> {
                let _ = &mut payload;
                self.calls += 1;
                Ok(format!("{}:{}", String::from_utf8_lossy(payload).to_uppercase(), self.calls).into_bytes())
            }
        }
    }
}
"#;

fn cargo(project: &Path, target: &Path, args: &[&str]) -> Output {
    Command::new("cargo")
        .current_dir(project)
        .args(args)
        .args([
            "--offline",
            "-j2",
            "--target",
            "wasm32-unknown-unknown",
            "--target-dir",
        ])
        .arg(target)
        .output()
        .expect("run author compiler")
}

fn success(output: Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn component(core: &[u8]) -> Vec<u8> {
    wit_component::ComponentEncoder::default()
        .module(core)
        .unwrap()
        .validate(true)
        .encode()
        .unwrap()
}

#[test]
fn rust_contracts_survive_lto_inject_multiple_clients_and_reject_missing_declarations() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .map(|path| {
            if path.is_absolute() {
                path
            } else {
                root.join(path)
            }
        })
        .unwrap_or_else(|| root.join("target"));
    let project = target.join(format!("authoring-source-{}", std::process::id()));
    let build = target.join("authoring-build");
    fs::create_dir_all(project.join("src")).unwrap();
    fs::write(
        project.join("Cargo.toml"),
        format!(
            r#"
[package]
name = "author-contract-test"
version = "0.1.0"
edition = "2024"
[workspace]
[lib]
crate-type = ["cdylib"]
[features]
provider = []
[dependencies]
kernel-sdk = {{ path = {:?} }}
example-contracts = {{ path = {:?} }}
[profile.release]
lto = "fat"
"#,
            root.join("sdk"),
            root.join("examples/plugins/contracts")
        ),
    )
    .unwrap();
    let source = project.join("src/lib.rs");
    fs::write(&source, SOURCE).unwrap();
    success(cargo(&project, &build, &["build", "--release"]));
    let wasm = build.join("wasm32-unknown-unknown/release/author_contract_test.wasm");
    let caller_core = fs::read(&wasm).unwrap();
    let caller_manifest = Manifest::from_wasm(&caller_core).unwrap();
    assert_eq!(caller_manifest.id, "test.consumer");
    assert_eq!(caller_manifest.version.to_string(), "9.0.0");
    assert_eq!(caller_manifest.dependencies.len(), 3);
    assert_eq!(
        caller_manifest.dependencies["first::A"].id,
        "example:uppercase"
    );
    assert_eq!(
        caller_manifest.dependencies["first::B"].version.to_string(),
        "1.0.0"
    );
    assert_eq!(
        caller_manifest.provides["test:left"].commands["run"].dependencies,
        ["first::A", "first::B"]
    );
    assert_eq!(
        caller_manifest.provides["test:right"].commands["run"].dependencies,
        ["second::A"]
    );
    assert_eq!(caller_manifest.provides["test:left"].commands.len(), 1);
    assert_eq!(caller_manifest.provides.len(), 2);
    let caller = component(&caller_core);
    assert_eq!(Manifest::from_wasm(&caller).unwrap(), caller_manifest);

    success(cargo(
        &project,
        &build,
        &["build", "--locked", "--release", "--features", "provider"],
    ));
    let provider_core = fs::read(&wasm).unwrap();
    let provider_manifest = Manifest::from_wasm(&provider_core).unwrap();
    assert!(provider_manifest.dependencies.is_empty());
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let provider = kernel
        .install(provider_manifest, &component(&provider_core))
        .unwrap();
    let caller = kernel.install(caller_manifest, &caller).unwrap();
    let activation = kernel
        .activate(vec![
            InstanceSpec::new("caller", caller)
                .bind("first::A", BindingTarget::Batch("one".into()))
                .bind("first::B", BindingTarget::Batch("two".into()))
                .bind("second::A", BindingTarget::Batch("one".into())),
            InstanceSpec::new("one", provider),
            InstanceSpec::new("two", provider),
        ])
        .unwrap();
    let ids = block_on(async { futures::join!(kernel.drive(), activation.wait()).1 }).unwrap();
    for (capability, expected) in [
        ("test:left", &b"ADA:1|ADA:1"[..]),
        ("test:right", &b"ADA:2"[..]),
    ] {
        let handle = kernel.capability(ids[0], capability).unwrap();
        let operation = kernel.submit(&handle, "run", b"Ada".to_vec()).unwrap();
        let response =
            block_on(async { futures::join!(kernel.drive(), operation.wait()).1 }).unwrap();
        assert_eq!(response, expected);
    }
    for id in ids {
        let operation = kernel.stop(id).unwrap();
        block_on(async { futures::join!(kernel.drive(), operation.wait()).1 }).unwrap();
    }

    // An incremental rebuild must replace the artifact contract from Rust alone.
    let changed = SOURCE.replace(
        "#[require] type B = example_contracts::UppercaseClient;",
        "#[require] type B = example_contracts::UppercaseClient; #[require] type Extra = example_contracts::UppercaseClient;",
    );
    fs::write(&source, changed).unwrap();
    success(cargo(&project, &build, &["build", "--locked", "--release"]));
    let updated = Manifest::from_wasm(&fs::read(&wasm).unwrap()).unwrap();
    assert_eq!(updated.dependencies.len(), 4);
    assert_eq!(
        updated.provides["test:left"].commands["run"].dependencies,
        ["first::A", "first::B", "first::Extra"],
    );
    assert!(!project.join("plugin.toml").exists());

    // These are real compiler failures, not matches against expansion strings.
    for (bad_source, diagnostic) in [
        (
            SOURCE.replace("#[require] type A", "type A"),
            "dependency parameters must use a #[require] type alias",
        ),
        (
            SOURCE.replace(
                "fn run(&mut self, a: A, b: B",
                "fn omitted(&mut self, a: A, b: B",
            ),
            "missing method from the provided Rust interface",
        ),
    ] {
        fs::write(&source, bad_source).unwrap();
        let output = cargo(&project, &build, &["check", "--locked"]);
        assert!(!output.status.success(), "invalid contract compiled");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(diagnostic),
            "expected {diagnostic}: {stderr}"
        );
    }
    fs::write(&source, SOURCE).unwrap();
}
