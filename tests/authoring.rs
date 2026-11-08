use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use futures::executor::block_on;
use kernel::{BindingTarget, InstanceSpec, Kernel, Limits, Manifest};

// A real state implements two real traits with the same method name. Contract
// identity follows Rust's trait resolution, including imports renamed by `use`.
const SOURCE: &str = r#"
use kernel_sdk::CallError;
#[kernel_sdk::interface(id="test:left", version="1.0.0")]
pub trait Left {
    fn run(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError>;
    #[cfg(any())]
    fn hidden(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError>;
}
#[kernel_sdk::interface(id="test:right", version="2.0.0")]
pub trait Right { fn run(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError>; }
#[kernel_sdk::interface(id="test:raw", version="3.0.0")]
pub trait Raw { fn r#type(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError>; }

#[cfg(not(feature="provider"))]
#[kernel_sdk::plugin]
mod consumer {
    use crate::{Left as First, Right};
    use kernel_sdk::CallError;
    #[provider]
    struct State {
        #[require] first: example_contracts::UppercaseClient,
        #[require] second: example_contracts::UppercaseClient,
        #[require] shared: crate::RawClient,
        #[cfg(any())]
        #[require] never: nonexistent::Client,
        calls: usize,
        #[cfg(any())] ignored: nonexistent::Type,
    }
    #[export]
    impl First for self::State {
        fn run(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError> {
            self.calls += 1;
            let mut result = self.first.convert(payload)?;
            result.push(b'|');
            result.extend(self.second.convert(payload)?);
            result.extend(format!(":{}", self.calls).into_bytes());
            Ok(result)
        }
        #[cfg(any())]
        fn run(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError> { Ok(payload.to_vec()) }
        #[cfg(any())]
        fn hidden(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError> { Ok(payload.to_vec()) }
    }
    type StateAlias = State;
    #[export]
    impl Right for StateAlias {
        fn run(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError> {
            self.calls += 1;
            let mut result = self.shared.r#type(payload)?;
            result.extend(format!(":{}", self.calls).into_bytes());
            Ok(result)
        }
    }
    #[cfg(any())]
    #[export]
    impl nonexistent::Trait for State {
        fn run(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError> { Ok(payload.to_vec()) }
    }
}

#[cfg(feature="provider")]
#[kernel_sdk::plugin(id="test.provider", version="9.0.0")]
mod provider {
    use example_contracts::Uppercase as ExternalProtocol;
    #[provider]
    struct State { calls: usize }
    #[export]
    impl ExternalProtocol for State {
        fn convert(&mut self, mut payload: &[u8]) -> Result<Vec<u8>, kernel_sdk::CallError> {
            let _ = &mut payload;
            self.calls += 1;
            Ok(format!("{}:{}", String::from_utf8_lossy(payload).to_uppercase(), self.calls).into_bytes())
        }
    }
    #[export]
    impl crate::Raw for State {
        fn r#type(&mut self, payload: &[u8]) -> Result<Vec<u8>, kernel_sdk::CallError> {
            <Self as ExternalProtocol>::convert(self, payload)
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
    let cargo_manifest = format!(
        r#"
[package]
name = "author-contract-test"
version = "0.7.3"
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
    );
    fs::write(project.join("Cargo.toml"), &cargo_manifest).unwrap();
    let source = project.join("src/lib.rs");
    fs::write(&source, SOURCE).unwrap();
    success(cargo(&project, &build, &["build", "--release"]));
    let wasm = build.join("wasm32-unknown-unknown/release/author_contract_test.wasm");
    let caller_core = fs::read(&wasm).unwrap();
    let caller_manifest = Manifest::from_wasm(&caller_core).unwrap();
    assert_eq!(caller_manifest.id, "author-contract-test");
    assert_eq!(caller_manifest.version.to_string(), "0.7.3");
    assert_eq!(caller_manifest.dependencies.len(), 3);
    assert_eq!(
        caller_manifest.dependencies["first"].id,
        "example:uppercase"
    );
    assert_eq!(
        caller_manifest.dependencies["second"].version.to_string(),
        "1.0.0"
    );
    assert_eq!(caller_manifest.dependencies["shared"].id, "test:raw");
    for capability in ["test:left", "test:right"] {
        assert_eq!(
            caller_manifest.provides[capability].commands["run"].dependencies,
            ["first", "second", "shared"]
        );
        assert_eq!(caller_manifest.provides[capability].commands.len(), 1);
    }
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
    assert_eq!(provider_manifest.id, "test.provider");
    assert_eq!(provider_manifest.version.to_string(), "9.0.0");
    assert_eq!(
        provider_manifest.provides["example:uppercase"]
            .version
            .to_string(),
        "1.0.0"
    );
    assert!(provider_manifest.dependencies.is_empty());
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let provider = kernel
        .install(provider_manifest, &component(&provider_core))
        .unwrap();
    let caller = kernel.install(caller_manifest, &caller).unwrap();
    let activation = kernel
        .activate(vec![
            InstanceSpec::new("caller", caller)
                .bind("first", BindingTarget::Batch("one".into()))
                .bind("second", BindingTarget::Batch("two".into()))
                .bind("shared", BindingTarget::Batch("one".into())),
            InstanceSpec::new("one", provider),
            InstanceSpec::new("two", provider),
        ])
        .unwrap();
    let ids = block_on(async { futures::join!(kernel.drive(), activation.wait()).1 }).unwrap();
    for (capability, expected) in [
        ("test:left", &b"ADA:1|ADA:1:1"[..]),
        ("test:right", &b"ADA:2:2"[..]),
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
        assert_eq!(kernel.snapshot(id).unwrap().resource_handles, 0);
    }

    // Incremental Rust changes update every command's shared dependency set.
    let changed = SOURCE.replace(
        "#[require] shared: crate::RawClient,",
        "#[require] shared: crate::RawClient, #[require] extra: example_contracts::UppercaseClient,",
    );
    fs::write(&source, changed).unwrap();
    success(cargo(&project, &build, &["build", "--locked", "--release"]));
    let updated = Manifest::from_wasm(&fs::read(&wasm).unwrap()).unwrap();
    assert_eq!(updated.dependencies.len(), 4);
    for capability in ["test:left", "test:right"] {
        assert_eq!(
            updated.provides[capability].commands["run"].dependencies,
            ["first", "second", "shared", "extra"]
        );
    }
    assert!(!project.join("plugin.toml").exists());

    // Defaults and each explicit override are independent; protocol version is not
    // the Cargo release version. No proc-macro-crate environment is consulted.
    for (attribute, id, version) in [
        ("#[kernel_sdk::plugin(id=\"custom\")]", "custom", "0.7.3"),
        (
            "#[kernel_sdk::plugin(version=\"3.2.1\")]",
            "author-contract-test",
            "3.2.1",
        ),
    ] {
        fs::write(
            &source,
            SOURCE.replace(
                "#[kernel_sdk::plugin]\nmod consumer",
                &format!("{attribute}\nmod consumer"),
            ),
        )
        .unwrap();
        success(cargo(&project, &build, &["build", "--locked", "--release"]));
        let manifest = Manifest::from_wasm(&fs::read(&wasm).unwrap()).unwrap();
        assert_eq!(manifest.id, id);
        assert_eq!(manifest.version.to_string(), version);
    }
    fs::write(&source, SOURCE).unwrap();
    fs::write(
        project.join("Cargo.toml"),
        cargo_manifest.replace("0.7.3", "0.8.4"),
    )
    .unwrap();
    success(cargo(&project, &build, &["build", "--release"]));
    let manifest = Manifest::from_wasm(&fs::read(&wasm).unwrap()).unwrap();
    assert_eq!(manifest.version.to_string(), "0.8.4");
    assert_eq!(manifest.provides["test:left"].version.to_string(), "1.0.0");

    // These are real Rust compiler failures, not expansion-string assertions.
    for (bad_source, diagnostic) in [
        (SOURCE.replace("#[require] first:", "first:"), "Default"),
        (SOURCE.replacen("fn run(&mut self", "fn missing(&mut self", 1), "not all trait items implemented"),
        ("#[kernel_sdk::plugin] mod missing { struct State; }".to_owned(), "exactly one #[provider]"),
        (SOURCE.replace("#[provider]", ""), "#[require] belongs on a field"),
        (SOURCE.replace("#[kernel_sdk::plugin]\nmod consumer", "#[kernel_sdk::plugin(state=State)]\nmod consumer"), "state is no longer"),
        (r#"
            #[kernel_sdk::interface(id="test:wrong", version="1.0.0")]
            pub trait Api { fn call(&mut self, p: &[u8]) -> Result<Vec<u8>, kernel_sdk::CallError>; }
            #[kernel_sdk::plugin] mod wrong {
                #[provider] struct Actual;
                struct Other;
                impl super::Api for Actual {
                    fn call(&mut self, p: &[u8]) -> Result<Vec<u8>, kernel_sdk::CallError> { Ok(p.to_vec()) }
                }
                #[export] impl super::Api for Other {
                    fn call(&mut self, p: &[u8]) -> Result<Vec<u8>, kernel_sdk::CallError> { Ok(p.to_vec()) }
                }
            }
        "#.to_owned(), "mismatched types"),
    ] {
        fs::write(&source, bad_source).unwrap();
        let output = cargo(&project, &build, &["check", "--locked"]);
        assert!(!output.status.success(), "invalid contract compiled");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(diagnostic), "expected {diagnostic}: {stderr}");
    }
    fs::write(&source, SOURCE).unwrap();
}
