#![cfg(all(feature = "client-generation", feature = "packaging"))]

mod support;

use std::{
    fs,
    path::{Path, PathBuf},
};

use ostler::{
    ActivationSite, AssemblyRequest, BindingTarget, Error, InstanceCandidate, InstanceSpec, Kernel,
    Limits, PluginPackager, generate_guest_client, read_package_manifest,
};

const COUNTER: &str = "test:counter\"\\api";
const REPORT: &str = "test:generated-report";

const PROVIDER: &str = r#"
#[kernel_sdk::plugin(id = "test:counter\"\\api", version = "1.2.3", api_version = "4.5.6")]
mod provider {
    use kernel_sdk::CallError;
    #[provider]
    struct Counter { total: usize }
    #[export]
    impl Counter {
        pub fn add(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError> {
            self.total += payload.len();
            Ok(self.total.to_string().into_bytes())
        }
        pub fn r#type(&self, _payload: &[u8]) -> Result<Vec<u8>, CallError> {
            Ok(format!("type:{}", self.total).into_bytes())
        }
        pub fn r#gen(&self, _payload: &[u8]) -> Result<Vec<u8>, CallError> {
            Ok(self.total.to_string().into_bytes())
        }
        pub fn r#async(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError> {
            self.total += 2 * payload.len();
            Ok(self.total.to_string().into_bytes())
        }
        pub fn fail(&self, payload: &[u8]) -> Result<Vec<u8>, CallError> {
            Err(CallError::Application(payload.to_vec()))
        }
    }
}
"#;

const CONSUMER: &str = r#"
mod counter_api;
mod vec_api;
mod result_api;
mod core_api;
mod str_api;
mod byte_api;
mod keyword_api;
mod gen_api;
mod client_api;
mod std_api;
mod sdk_api;

#[kernel_sdk::plugin(id = "test:generated-report", version = "2.0.0", api_version = "1.0.0")]
mod consumer {
    use kernel_sdk::CallError;
    type OptionalCounter = ::core::option::Option<crate::counter_api::CounterClient>;
    #[provider]
    struct Report {
        #[require]
        counter: crate::counter_api::CounterClient,
        #[require]
        bonus: OptionalCounter,
    }
    #[export]
    impl Report {
        pub fn accumulate(&self, payload: &[u8]) -> Result<Vec<u8>, CallError> {
            let mut result = self.counter.add(payload)?;
            result.push(b'|');
            result.extend(self.counter.r#type(&[])?);
            Ok(result)
        }
        pub fn double(&self, payload: &[u8]) -> Result<Vec<u8>, CallError> {
            self.counter.r#async(payload)?;
            self.counter.r#gen(&[])
        }
        pub fn bonus(&self, payload: &[u8]) -> Result<Vec<u8>, CallError> {
            match &self.bonus {
                Some(bonus) => bonus.add(payload),
                None => Ok(b"none".to_vec()),
            }
        }
        pub fn reject(&self, payload: &[u8]) -> Result<Vec<u8>, CallError> {
            self.counter.fail(payload)
        }
        pub fn forbidden(&self, payload: &[u8]) -> Result<Vec<u8>, CallError> {
            self.counter.add(payload)
        }
    }
}
"#;

struct Project {
    directory: PathBuf,
    build: PathBuf,
}

impl Project {
    fn new() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let workspace = root.parent().unwrap().parent().unwrap();
        let target = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .map(|path| {
                if path.is_absolute() {
                    path
                } else {
                    workspace.join(path)
                }
            })
            .unwrap_or_else(|| workspace.join("target"));
        let directory = target.join(format!("client-generation-source-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        Self {
            directory,
            build: target.join("authoring-build"),
        }
    }

    fn guest(&self, name: &str, source: &str) -> PathBuf {
        let directory = self.directory.join(name);
        fs::create_dir_all(directory.join("src")).unwrap();
        fs::write(
            directory.join("Cargo.toml"),
            format!(
                r#"
[package]
name = "{name}"
version = "0.1.0"
edition = "2024"
[workspace]
[lib]
crate-type = ["cdylib"]
[dependencies]
kernel-sdk = {{ path = {:?} }}
[profile.release]
lto = "fat"
"#,
                Path::new(env!("CARGO_MANIFEST_DIR")).with_file_name("sdk")
            ),
        )
        .unwrap();
        fs::write(directory.join("src/lib.rs"), source).unwrap();
        directory
    }

    fn cargo(&self, directory: &Path, action: &str) -> std::process::Output {
        support::cargo_command()
            .current_dir(directory)
            .args([
                action,
                "--offline",
                "--release",
                "--target",
                "wasm32-unknown-unknown",
                "--target-dir",
            ])
            .arg(&self.build)
            .output()
            .expect("run isolated guest compiler")
    }

    fn package(&self, directory: &Path, name: &str, output_name: &str) -> PathBuf {
        let output = self.cargo(directory, "build");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let core = self
            .build
            .join("wasm32-unknown-unknown/release")
            .join(format!("{}.wasm", name.replace('-', "_")));
        let package = self.directory.join(output_name);
        PluginPackager::default().package(core, &package).unwrap();
        package
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

fn invoke(
    kernel: &mut Kernel, id: ostler::InstanceId, capability: &str, method: &str, payload: &[u8],
) -> ostler::Result<Vec<u8>> {
    let handle = kernel.capability(id, capability)?;
    let operation = kernel.submit(&handle, method, payload.to_vec())?;
    futures::executor::block_on(support::wait(kernel, operation))
}

#[test]
fn generated_clients_bind_independent_guests_and_preserve_runtime_boundaries() {
    let project = Project::new();
    let provider = project.guest("generated-provider", PROVIDER);
    let provider_package = project.package(&provider, "generated-provider", "provider-v1-package");
    let provider_manifest = read_package_manifest(&provider_package).unwrap();
    assert_eq!(provider_manifest.version.to_string(), "1.2.3");
    assert_eq!(
        provider_manifest.provides[COUNTER].version.to_string(),
        "4.5.6"
    );
    let provider_component = fs::read(provider_package.join("plugin.wasm")).unwrap();
    let consumer = project.guest("generated-consumer", CONSUMER);

    // Capability metadata, not the containing package's identity/version, defines
    // the client contract. This is also valid for independently versioned interfaces.
    let mut catalog = provider_manifest.clone();
    catalog.id = "different-package-identity".into();
    catalog.version = "9.9.9".parse().unwrap();
    for (module, name) in [
        ("counter_api", "CounterClient"),
        ("vec_api", "Vec"),
        ("result_api", "Result"),
        ("client_api", "Client"),
        ("std_api", "std"),
        ("sdk_api", "kernel_sdk"),
        ("core_api", "core"),
        ("str_api", "str"),
        ("byte_api", "u8"),
        ("keyword_api", "type"),
        ("gen_api", "gen"),
    ] {
        fs::write(
            consumer.join(format!("src/{module}.rs")),
            generate_guest_client(&catalog, COUNTER, name).unwrap(),
        )
        .unwrap();
    }
    let consumer_package = project.package(&consumer, "generated-consumer", "consumer-package");
    let mut consumer_manifest = read_package_manifest(&consumer_package).unwrap();
    assert!(!consumer_manifest.dependencies["counter"].optional);
    assert!(consumer_manifest.dependencies["bonus"].optional);
    assert_eq!(consumer_manifest.dependencies["bonus"].id, COUNTER);
    assert_eq!(
        consumer_manifest.provides[REPORT].commands["bonus"].dependencies,
        ["counter", "bonus"]
    );
    let consumer_component = fs::read(consumer_package.join("plugin.wasm")).unwrap();
    // A cached generated client must still obey the current command's permissions.
    consumer_manifest
        .provides
        .get_mut(REPORT)
        .unwrap()
        .commands
        .get_mut("forbidden")
        .unwrap()
        .dependencies
        .clear();

    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let provider_artifact = kernel
        .install(provider_manifest, &provider_component)
        .unwrap();
    let consumer_artifact = kernel
        .install(consumer_manifest.clone(), &consumer_component)
        .unwrap();
    assert!(matches!(
        support::activate(&mut kernel, vec![InstanceSpec::new("missing", consumer_artifact)]),
        Err(Error::MissingDependency { alias, .. }) if alias == "counter"
    ));
    let plan = kernel
        .assemble(
            AssemblyRequest::new(["report"])
                .allow_start(
                    InstanceCandidate::new("report", consumer_artifact)
                        .bind("counter", BindingTarget::Batch("counter".into())),
                )
                .allow_start(InstanceCandidate::new("counter", provider_artifact))
                .allow_start(InstanceCandidate::new("unused-bonus", provider_artifact)),
        )
        .unwrap();
    assert_eq!(
        plan.starts()
            .iter()
            .map(|instance| instance.name.as_str())
            .collect::<Vec<_>>(),
        ["report", "counter"]
    );
    let ids = support::activate(
        &mut kernel,
        vec![
            InstanceSpec::new("report", consumer_artifact)
                .bind("counter", BindingTarget::Batch("counter".into())),
            InstanceSpec::new("counter", provider_artifact),
        ],
    )
    .unwrap();
    assert_eq!(kernel.snapshot(ids[0]).unwrap().resource_handles, 1);
    assert_eq!(
        invoke(&mut kernel, ids[0], REPORT, "bonus", b"ignored").unwrap(),
        b"none"
    );
    assert_eq!(
        invoke(&mut kernel, ids[0], REPORT, "accumulate", b"ab").unwrap(),
        b"2|type:2"
    );
    assert_eq!(
        invoke(&mut kernel, ids[0], REPORT, "double", b"xyz").unwrap(),
        b"8"
    );
    assert_eq!(
        invoke(&mut kernel, ids[0], REPORT, "accumulate", b"c").unwrap(),
        b"9|type:9"
    );
    assert_eq!(
        invoke(&mut kernel, ids[0], REPORT, "reject", &[0, 255, 42]),
        Err(Error::Application(vec![0, 255, 42]))
    );
    assert_eq!(
        invoke(&mut kernel, ids[0], REPORT, "forbidden", b"denied"),
        Err(Error::NotBound("counter".into()))
    );
    assert_eq!(
        invoke(&mut kernel, ids[1], COUNTER, "type", &[]).unwrap(),
        b"type:9"
    );

    // Change only the implementation version, rebuilding in the same cached guest project.
    let upgraded_source = PROVIDER.replace("version = \"1.2.3\"", "version = \"1.2.4\"");
    fs::write(provider.join("src/lib.rs"), &upgraded_source).unwrap();
    let upgraded_package =
        project.package(&provider, "generated-provider", "provider-v1-2-4-package");
    let upgraded_manifest = read_package_manifest(&upgraded_package).unwrap();
    assert_eq!(upgraded_manifest.version.to_string(), "1.2.4");
    assert_eq!(upgraded_manifest.provides[COUNTER].version.to_string(), "4.5.6");
    let upgraded_artifact = kernel
        .install(
            upgraded_manifest,
            &fs::read(upgraded_package.join("plugin.wasm")).unwrap(),
        )
        .unwrap();
    let upgraded_provider = support::activate(
        &mut kernel,
        vec![InstanceSpec::new("upgraded-counter", upgraded_artifact)],
    )
    .unwrap()[0];
    // Reuse the already installed consumer's exact Wasm bytes, without regenerating
    // its client or rebuilding it, and explicitly bind it to the new instance
    // while also binding the optional `bonus` dependency to the original provider.
    let upgraded_consumer = support::activate(
        &mut kernel,
        vec![
            InstanceSpec::new("upgraded-report", consumer_artifact)
                .bind("counter", BindingTarget::Existing(upgraded_provider))
                .bind("bonus", BindingTarget::Existing(ids[1])),
        ],
    )
    .unwrap()[0];
    assert_eq!(
        kernel.snapshot(upgraded_consumer).unwrap().resource_handles,
        2
    );
    assert_eq!(
        invoke(&mut kernel, upgraded_consumer, REPORT, "accumulate", b"new").unwrap(),
        b"3|type:3"
    );
    assert_eq!(
        invoke(&mut kernel, upgraded_consumer, REPORT, "bonus", b"abcd").unwrap(),
        b"13"
    );
    assert_eq!(
        invoke(&mut kernel, ids[1], COUNTER, "type", &[]).unwrap(),
        b"type:13"
    );

    // Optional dependency resolution must propagate Err(CallError::NotBound) from
    // the host rather than treating an undeclared/rejected alias as Ok(None).
    let mut undeclared_bonus_manifest = consumer_manifest;
    undeclared_bonus_manifest.dependencies.remove("bonus");
    for command in undeclared_bonus_manifest
        .provides
        .get_mut(REPORT)
        .unwrap()
        .commands
        .values_mut()
    {
        command.dependencies.retain(|alias| alias != "bonus");
    }
    let undeclared_bonus_artifact = kernel
        .install(undeclared_bonus_manifest, &consumer_component)
        .unwrap();
    assert!(matches!(
        support::activate(
            &mut kernel,
            vec![
                InstanceSpec::new("undeclared-bonus", undeclared_bonus_artifact)
                    .bind("counter", BindingTarget::Existing(upgraded_provider)),
            ],
        ),
        Err(Error::ActivationFailed {
            at: ActivationSite::Init(instance),
            cause,
            ..
        }) if instance.name == "undeclared-bonus"
            && matches!(*cause, Error::NotBound(ref alias) if alias == "bonus")
    ));

    // Keep that implementation version, but compile a genuinely different API
    // version into the provider rather than editing its packaged manifest.
    fs::write(
        provider.join("src/lib.rs"),
        upgraded_source.replace("api_version = \"4.5.6\"", "api_version = \"4.5.7\""),
    )
    .unwrap();
    let incompatible_package = project.package(
        &provider,
        "generated-provider",
        "provider-api-4-5-7-package",
    );
    let incompatible_manifest = read_package_manifest(&incompatible_package).unwrap();
    assert_eq!(incompatible_manifest.version.to_string(), "1.2.4");
    assert_eq!(
        incompatible_manifest.provides[COUNTER].version.to_string(),
        "4.5.7"
    );
    let incompatible_artifact = kernel
        .install(
            incompatible_manifest,
            &fs::read(incompatible_package.join("plugin.wasm")).unwrap(),
        )
        .unwrap();
    let incompatible_provider = support::activate(
        &mut kernel,
        vec![InstanceSpec::new("incompatible-counter", incompatible_artifact)],
    )
    .unwrap()[0];
    assert!(matches!(
        support::activate(
            &mut kernel,
            vec![
                InstanceSpec::new("stale-report", consumer_artifact)
                    .bind("counter", BindingTarget::Existing(incompatible_provider)),
            ]
        ),
        Err(Error::Incompatible(id)) if id == COUNTER
    ));

    // Missing named methods fail in the independently compiled consumer, not at runtime.
    fs::write(
        consumer.join("src/lib.rs"),
        CONSUMER.replace(".add(payload)", ".removed(payload)"),
    )
    .unwrap();
    let output = project.cargo(&consumer, "check");
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("no method named `removed`"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    assert!(matches!(kernel.stop(ids[1]), Err(Error::HasConsumers(_))));
    let stale_handle = kernel.capability(ids[1], COUNTER).unwrap();
    support::stop(&mut kernel, ids[0]).unwrap();
    assert_eq!(kernel.snapshot(ids[0]).unwrap().resource_handles, 0);
    // An explicitly bound optional dependency also protects its provider from stop.
    assert_eq!(
        kernel.stop(ids[1]).unwrap_err(),
        Error::HasConsumers(vec![upgraded_consumer])
    );
    assert_eq!(
        kernel.stop(upgraded_provider).unwrap_err(),
        Error::HasConsumers(vec![upgraded_consumer])
    );
    support::stop(&mut kernel, upgraded_consumer).unwrap();
    assert_eq!(
        kernel.snapshot(upgraded_consumer).unwrap().resource_handles,
        0
    );
    support::stop(&mut kernel, ids[1]).unwrap();
    assert_eq!(
        kernel.submit(&stale_handle, "add", vec![]).unwrap_err(),
        Error::Revoked
    );
    support::stop(&mut kernel, upgraded_provider).unwrap();
    support::stop(&mut kernel, incompatible_provider).unwrap();
}
