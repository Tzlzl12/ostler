mod support;

use std::{fs, path::Path, process::Output};

use futures::executor::block_on;
use ostler::{BindingTarget, InstanceSpec, Kernel, Limits, Manifest};

// Trait and inherent exports share one real state. Contract identity follows
// Rust's trait resolution, including imports renamed by `use`.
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
#[kernel_sdk::plugin(api_version="4.5.6")]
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
    #[export]
    impl State {
        pub fn run(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError> {
            self.calls += 1;
            let mut result = self.first.convert(payload)?;
            result.extend(format!(":{}", self.calls).into_bytes());
            Ok(result)
        }
        fn helper<T>(&self, value: T) -> T { value }
        pub(crate) fn local(&self) -> usize { self.calls }
        #[cfg(any())]
        pub fn hidden(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError> {
            Ok(payload.to_vec())
        }
    }
    #[export]
    impl StateAlias {
        const INTERNAL: usize = 1;
        pub fn r#type(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError> {
            self.calls += Self::INTERNAL;
            Ok(self.helper(format!("{}:{}", String::from_utf8_lossy(payload), self.calls).into_bytes()))
        }
    }
    impl State {
        pub fn unexported(&self) -> usize { self.calls }
    }
    #[cfg(any())]
    #[export]
    impl nonexistent::State {
        pub fn absent(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError> {
            Ok(payload.to_vec())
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
    #[export]
    impl State {
        #[cfg(any())]
        pub fn absent(&mut self, payload: &[u8]) -> Result<Vec<u8>, kernel_sdk::CallError> {
            Ok(payload.to_vec())
        }
    }
}
"#;

fn cargo(project: &Path, target: &Path, args: &[&str]) -> Output {
    support::cargo_command()
        .current_dir(project)
        .args(args)
        .args([
            "--offline",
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
    let workspace = root.parent().unwrap().parent().unwrap();
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .map(|path| {
            if path.is_absolute() {
                path
            } else {
                workspace.join(path)
            }
        })
        .unwrap_or_else(|| workspace.join("target"));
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
        root.with_file_name("sdk"),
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
    let direct = &caller_manifest.provides["author-contract-test"];
    assert_eq!(direct.version.to_string(), "4.5.6");
    assert_eq!(
        direct
            .commands
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["run", "type"]
    );
    for capability in ["test:left", "test:right", "author-contract-test"] {
        assert_eq!(
            caller_manifest.provides[capability].commands["run"].dependencies,
            ["first", "second", "shared"]
        );
        assert_eq!(
            caller_manifest.provides[capability].commands.len(),
            if capability == "author-contract-test" {
                2
            } else {
                1
            }
        );
    }
    assert_eq!(caller_manifest.provides.len(), 3);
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
    assert!(!provider_manifest.provides.contains_key("test.provider"));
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
    for (capability, method, expected) in [
        ("test:left", "run", &b"ADA:1|ADA:1:1"[..]),
        ("test:right", "run", &b"ADA:2:2"[..]),
        ("author-contract-test", "run", &b"ADA:3:3"[..]),
        ("author-contract-test", "type", &b"Ada:4"[..]),
    ] {
        let handle = kernel.capability(ids[0], capability).unwrap();
        let operation = kernel.submit(&handle, method, b"Ada".to_vec()).unwrap();
        let response =
            block_on(async { futures::join!(kernel.drive(), operation.wait()).1 }).unwrap();
        assert_eq!(response, expected);
    }
    let direct = kernel.capability(ids[0], "author-contract-test").unwrap();
    for hidden in ["helper", "local", "hidden", "unexported", "absent"] {
        assert!(matches!(
            kernel.submit(&direct, hidden, Vec::new()),
            Err(ostler::Error::UnknownCommand { .. })
        ));
    }
    for id in ids {
        let operation = kernel.stop(id).unwrap();
        block_on(async { futures::join!(kernel.drive(), operation.wait()).1 }).unwrap();
        assert_eq!(kernel.snapshot(id).unwrap().resource_handles, 0);
    }

    // Incremental Rust changes update every command's shared dependency set,
    // including optional interface clients resolved through std::option::Option.
    let changed = SOURCE
        .replace(
            "#[require] shared: crate::RawClient,",
            "#[require] shared: crate::RawClient, #[require] extra: std::option::Option<example_contracts::UppercaseClient>,",
        )
        .replace(
            "let mut result = self.first.convert(payload)?;",
            "let mut result = self.first.convert(payload)?; if let Some(extra) = self.extra.as_mut() { result.push(b'+'); result.extend(extra.convert(payload)?); }",
        );
    fs::write(&source, changed).unwrap();
    success(cargo(&project, &build, &["build", "--locked", "--release"]));
    let updated_core = fs::read(&wasm).unwrap();
    let updated = Manifest::from_wasm(&updated_core).unwrap();
    assert_eq!(updated.dependencies.len(), 4);
    assert!(!updated.dependencies["first"].optional);
    assert!(!updated.dependencies["second"].optional);
    assert!(!updated.dependencies["shared"].optional);
    assert!(updated.dependencies["extra"].optional);
    assert_eq!(updated.dependencies["extra"].id, "example:uppercase");
    for capability in ["test:left", "test:right", "author-contract-test"] {
        assert_eq!(
            updated.provides[capability].commands["run"].dependencies,
            ["first", "second", "shared", "extra"]
        );
    }
    assert!(!project.join("plugin.toml").exists());
    let updated_artifact = kernel
        .install(updated, &component(&updated_core))
        .unwrap();
    let provider_id = block_on(async {
        let op = kernel
            .activate(vec![InstanceSpec::new("opt-provider", provider)])
            .unwrap();
        futures::join!(kernel.drive(), op.wait()).1
    })
    .unwrap()[0];
    let unbound_id = block_on(async {
        let op = kernel
            .activate(vec![
                InstanceSpec::new("opt-unbound", updated_artifact)
                    .bind("first", BindingTarget::Existing(provider_id))
                    .bind("second", BindingTarget::Existing(provider_id))
                    .bind("shared", BindingTarget::Existing(provider_id)),
            ])
            .unwrap();
        futures::join!(kernel.drive(), op.wait()).1
    })
    .unwrap()[0];
    assert_eq!(kernel.snapshot(unbound_id).unwrap().resource_handles, 3);
    let handle = kernel.capability(unbound_id, "author-contract-test").unwrap();
    let response = block_on(async {
        let op = kernel.submit(&handle, "run", b"Ada".to_vec()).unwrap();
        futures::join!(kernel.drive(), op.wait()).1
    })
    .unwrap();
    assert_eq!(response, b"ADA:1:1");
    let stop = kernel.stop(unbound_id).unwrap();
    block_on(async { futures::join!(kernel.drive(), stop.wait()).1 }).unwrap();

    let bound_id = block_on(async {
        let op = kernel
            .activate(vec![
                InstanceSpec::new("opt-bound", updated_artifact)
                    .bind("first", BindingTarget::Existing(provider_id))
                    .bind("second", BindingTarget::Existing(provider_id))
                    .bind("shared", BindingTarget::Existing(provider_id))
                    .bind("extra", BindingTarget::Existing(provider_id)),
            ])
            .unwrap();
        futures::join!(kernel.drive(), op.wait()).1
    })
    .unwrap()[0];
    assert_eq!(kernel.snapshot(bound_id).unwrap().resource_handles, 4);
    let handle = kernel.capability(bound_id, "author-contract-test").unwrap();
    let response = block_on(async {
        let op = kernel.submit(&handle, "run", b"Ada".to_vec()).unwrap();
        futures::join!(kernel.drive(), op.wait()).1
    })
    .unwrap();
    assert_eq!(response, b"ADA:2+ADA:3:1");
    for id in [bound_id, provider_id] {
        let stop = kernel.stop(id).unwrap();
        block_on(async { futures::join!(kernel.drive(), stop.wait()).1 }).unwrap();
    }

    // Plugin identity and release overrides do not change either API version.
    for (attribute, id, version) in [
        ("#[kernel_sdk::plugin(id=\"custom\", api_version=\"4.5.6\")]", "custom", "0.7.3"),
        (
            "#[kernel_sdk::plugin(version=\"3.2.1\", api_version=\"4.5.6\")]",
            "author-contract-test",
            "3.2.1",
        ),
    ] {
        fs::write(
            &source,
            SOURCE.replace(
                "#[kernel_sdk::plugin(api_version=\"4.5.6\")]\nmod consumer",
                &format!("{attribute}\nmod consumer"),
            ),
        )
        .unwrap();
        success(cargo(&project, &build, &["build", "--locked", "--release"]));
        let manifest = Manifest::from_wasm(&fs::read(&wasm).unwrap()).unwrap();
        assert_eq!(manifest.id, id);
        assert_eq!(manifest.version.to_string(), version);
        assert_eq!(manifest.provides[id].version.to_string(), "4.5.6");
        assert_eq!(manifest.provides["test:left"].version.to_string(), "1.0.0");
        assert_eq!(manifest.provides["test:right"].version.to_string(), "2.0.0");
        if id != "author-contract-test" {
            assert!(!manifest.provides.contains_key("author-contract-test"));
        }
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
    assert_eq!(
        manifest.provides["author-contract-test"]
            .version
            .to_string(),
        "4.5.6"
    );

    // Disabled inherent exports need no API version and produce no empty capability.
    let disabled_source = r#"
        #[kernel_sdk::plugin]
        mod disabled {
            #[provider] struct State;
            #[export] impl State {
                #[cfg(any())]
                pub fn hidden(&self, p: &[u8]) -> Result<Vec<u8>, kernel_sdk::CallError> {
                    Ok(p.to_vec())
                }
            }
            #[cfg(any())]
            #[export] impl State {
                pub fn absent(&self, p: &[u8]) -> Result<Vec<u8>, kernel_sdk::CallError> {
                    Ok(p.to_vec())
                }
            }
        }
    "#;
    for source_text in [
        disabled_source.to_owned(),
        disabled_source.replace(
            "#[kernel_sdk::plugin]",
            "#[kernel_sdk::plugin(api_version=\"6.7.8\")]",
        ),
    ] {
        fs::write(&source, source_text).unwrap();
        success(cargo(&project, &build, &["build", "--locked", "--release"]));
        let manifest = Manifest::from_wasm(&fs::read(&wasm).unwrap()).unwrap();
        assert!(manifest.provides.is_empty());
    }

    // These are real Rust compiler failures, not expansion-string assertions.
    for (bad_source, diagnostic) in [
        (SOURCE.replace("api_version=\"4.5.6\"", ""), "api_version is required"),
        (SOURCE.replace("api_version=\"4.5.6\"", "api_version=\"4.5.6\", api_version=\"4.5.6\""), "duplicate option"),
        (SOURCE.replace("api_version=\"4.5.6\"", "api_version=123"), "expected string literal"),
        (disabled_source.replace("#[cfg(any())]", "#[cfg(all())]"), "api_version is required"),
        (SOURCE.replace("#[require] first:", "first:"), "Default"),
        (
            SOURCE.replace(
                "#[require] first: example_contracts::UppercaseClient,",
                "#[require] first: Option<Option<example_contracts::UppercaseClient>>,",
            ),
            "not satisfied",
        ),
        (SOURCE.replacen("fn run(&mut self", "fn missing(&mut self", 1), "not all trait items implemented"),
        ("#[kernel_sdk::plugin] mod missing { struct State; }".to_owned(), "exactly one #[provider]"),
        (SOURCE.replace("#[provider]", ""), "#[require] belongs on a field"),
        (SOURCE.replace("#[kernel_sdk::plugin(api_version=\"4.5.6\")]\nmod consumer", "#[kernel_sdk::plugin(state=State, api_version=\"4.5.6\")]\nmod consumer"), "state is no longer"),
        (SOURCE.replace("pub fn run(&mut self, payload: &[u8])", "pub fn run(&mut self, payload: &str)"), "this protocol profile takes &[u8]"),
        (SOURCE.replace("pub fn r#type", "pub async fn r#type"), "safe, synchronous and non-generic"),
        (SOURCE.replace("pub fn r#type", "pub fn run"), "duplicate definitions"),
        (r#"
            #[kernel_sdk::plugin(api_version="1.0.0")] mod wrong {
                #[provider] struct Actual;
                struct Other;
                #[export] impl Other {
                    pub fn call(&mut self, p: &[u8]) -> Result<Vec<u8>, kernel_sdk::CallError> {
                        Ok(p.to_vec())
                    }
                }
            }
        "#.to_owned(), "mismatched types"),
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
    // A standalone plugin needs neither a business trait nor a contracts crate.
    fs::write(
        &source,
        r#"
        #[kernel_sdk::plugin(id="standalone", version="1.2.3", api_version="2.3.4")]
        mod standalone {
            #[provider] struct Counter { count: usize }
            #[export] impl Counter {
                pub fn add(&mut self, p: &[u8]) -> Result<Vec<u8>, kernel_sdk::CallError> {
                    self.count += p.len();
                    Ok(self.count.to_string().into_bytes())
                }
            }
        }
    "#,
    )
    .unwrap();
    success(cargo(&project, &build, &["build", "--locked", "--release"]));
    let core = fs::read(&wasm).unwrap();
    let manifest = Manifest::from_wasm(&core).unwrap();
    assert_eq!(manifest.version.to_string(), "1.2.3");
    assert_eq!(manifest.provides["standalone"].version.to_string(), "2.3.4");
    let mut standalone = Kernel::new(Limits::default()).unwrap();
    let artifact = standalone.install(manifest, &component(&core)).unwrap();
    let activation = standalone
        .activate(vec![InstanceSpec::new("counter", artifact)])
        .unwrap();
    let ids = block_on(async { futures::join!(standalone.drive(), activation.wait()).1 }).unwrap();
    let handle = standalone.capability(ids[0], "standalone").unwrap();
    for (payload, expected) in [(vec![1, 2], b"2".to_vec()), (vec![3], b"3".to_vec())] {
        let operation = standalone.submit(&handle, "add", payload).unwrap();
        let response =
            block_on(async { futures::join!(standalone.drive(), operation.wait()).1 }).unwrap();
        assert_eq!(response, expected);
    }
    let stop = standalone.stop(ids[0]).unwrap();
    block_on(async { futures::join!(standalone.drive(), stop.wait()).1 }).unwrap();
    fs::write(&source, SOURCE).unwrap();
}
