mod support;

use std::collections::BTreeMap;

use ostler::{CommandDecl, Error, Kernel, Limits, Manifest, ProvidedCapability};
use semver::Version;

fn manifest_with_capability(
    id: &str, capability: &str, version: &str, commands: &[&str],
) -> Manifest {
    let commands = commands
        .iter()
        .map(|name| ((*name).to_owned(), CommandDecl::default()))
        .collect();
    Manifest {
        id: id.into(),
        version: Version::new(1, 0, 0),
        provides: BTreeMap::from([(
            capability.into(),
            ProvidedCapability {
                version: Version::parse(version).expect("semver"),
                commands,
            },
        )]),
        dependencies: BTreeMap::new(),
    }
}

#[test]
fn capability_exact_enforces_priority_and_exact_semver_matching() {
    let mut kernel = Kernel::new(Limits {
        max_history: 4,
        ..Limits::default()
    })
    .expect("kernel");
    let mut other_kernel = Kernel::new(Limits::default()).expect("other kernel");
    let foreign_instance = other_kernel
        .register_host(
            "foreign",
            manifest_with_capability("foreign", "api", "1.2.3", &["echo"]),
            |_cap: &str, _method: &str, payload: &[u8]| Ok(payload.to_vec()),
        )
        .expect("foreign host");
    assert_eq!(
        kernel
            .capability_exact(foreign_instance, "api", "1.2.3")
            .unwrap_err(),
        Error::Revoked
    );

    let host_id = kernel
        .register_host(
            "host-api",
            manifest_with_capability("host-api", "api", "1.2.3-alpha.1+build.7", &["echo"]),
            |_cap: &str, _method: &str, payload: &[u8]| Ok([b"host:", payload].concat()),
        )
        .expect("register host");

    assert_eq!(
        kernel
            .capability_exact(host_id, "missing", "1.2.3-alpha.1+build.7")
            .unwrap_err(),
        Error::NotBound("missing".into())
    );
    for mismatched in ["1.2.3", "1.2.3-alpha.1", "1.2.3-alpha.1+build.8", "1.2.4"] {
        assert_eq!(
            kernel
                .capability_exact(host_id, "api", mismatched)
                .unwrap_err(),
            Error::Incompatible("api".into()),
            "version {mismatched} must not match 1.2.3-alpha.1+build.7"
        );
    }

    let handle = kernel
        .capability_exact(host_id, "api", "1.2.3-alpha.1+build.7")
        .expect("exact semver including pre-release and build metadata matches");
    let op = kernel
        .submit(&handle, "echo", b"ok".to_vec())
        .expect("submit");
    assert_eq!(
        futures::executor::block_on(support::wait(&mut kernel, op)).expect("host reply"),
        b"host:ok"
    );

    let wasm_artifact = kernel
        .install(
            manifest_with_capability("wasm-api", "echo", "2.0.0-rc.1+meta.1", &["echo"]),
            &support::component(""),
        )
        .expect("install wasm");
    let wasm_id = support::activate(&mut kernel, vec![support::spec("wasm-api", wasm_artifact)])
        .expect("activate wasm")[0];
    let wasm_handle = kernel
        .capability_exact(wasm_id, "echo", "2.0.0-rc.1+meta.1")
        .expect("exact match on wasm instance");
    let wasm_op = kernel
        .submit(&wasm_handle, "echo", b"wasm".to_vec())
        .expect("submit wasm");
    assert_eq!(
        futures::executor::block_on(support::wait(&mut kernel, wasm_op)).expect("wasm reply"),
        b"wasm"
    );

    // Retained ended instance must report NotReady even if the requested version mismatches.
    support::stop(&mut kernel, host_id).expect("stop host");
    assert_eq!(
        kernel
            .capability_exact(host_id, "api", "9.9.9")
            .unwrap_err(),
        Error::NotReady
    );
    assert_eq!(
        kernel.submit(&handle, "echo", b"stale".to_vec()).unwrap_err(),
        Error::Revoked
    );

    // Evicted ended instance must report Revoked.
    let mut no_history = Kernel::new(Limits {
        max_history: 0,
        ..Limits::default()
    })
    .expect("no-history kernel");
    let ephemeral = no_history
        .register_host(
            "ephemeral",
            manifest_with_capability("ephemeral", "api", "1.0.0", &["echo"]),
            |_cap: &str, _method: &str, payload: &[u8]| Ok(payload.to_vec()),
        )
        .expect("register ephemeral");
    support::stop(&mut no_history, ephemeral).expect("stop ephemeral");
    assert_eq!(
        no_history
            .capability_exact(ephemeral, "api", "1.0.0")
            .unwrap_err(),
        Error::Revoked
    );
}

#[cfg(feature = "client-generation")]
mod generation {
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    use ostler::{ClientGenerationError, generate_host_client};

    use super::{manifest_with_capability, support};

    struct TempHostCrate {
        directory: PathBuf,
        build: PathBuf,
    }

    impl TempHostCrate {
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
            let directory = target.join(format!("host-client-source-{}", std::process::id()));
            let _ = fs::remove_dir_all(&directory);
            fs::create_dir_all(directory.join("src")).expect("create temp host crate");
            Self {
                directory,
                build: target.join("host-client-build"),
            }
        }
    }

    impl Drop for TempHostCrate {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }

    #[test]
    fn generate_host_client_validates_inputs_identically_to_guest_generator() {
        let mut invalid = manifest_with_capability("provider", "api", "1.0.0", &["run"]);
        invalid.id.clear();
        assert!(matches!(
            generate_host_client(&invalid, "api", "ApiClient"),
            Err(ClientGenerationError::InvalidManifest(_))
        ));

        let valid = manifest_with_capability("provider", "api", "1.0.0", &["run"]);
        assert!(matches!(
            generate_host_client(&valid, "missing", "ApiClient"),
            Err(ClientGenerationError::UnknownCapability { capability }) if capability == "missing"
        ));

        for bad_client in ["", "_", "crate", "self", "Self", "super", "r#Api", "bad-name"] {
            assert!(
                matches!(
                    generate_host_client(&valid, "api", bad_client),
                    Err(ClientGenerationError::InvalidClientName { name }) if name == bad_client
                ),
                "expected InvalidClientName for {bad_client:?}"
            );
        }

        let empty_cmd = manifest_with_capability("provider", "api", "1.0.0", &[""]);
        assert!(matches!(
            generate_host_client(&empty_cmd, "api", "ApiClient"),
            Err(ClientGenerationError::InvalidManifest(_))
        ));

        for bad_method in ["_", "crate", "self", "Self", "super", "r#run", "two-words"] {
            let manifest = manifest_with_capability("provider", "api", "1.0.0", &[bad_method]);
            assert!(
                matches!(
                    generate_host_client(&manifest, "api", "ApiClient"),
                    Err(ClientGenerationError::InvalidMethodName { capability, method })
                        if capability == "api" && method == bad_method
                ),
                "expected InvalidMethodName for {bad_method:?}"
            );
        }
    }

    #[test]
    fn generated_host_client_compiles_without_client_generation_feature_and_runs_end_to_end() {
        let manifest = manifest_with_capability(
            "host-api-provider",
            "echo",
            "1.2.3-rc.1+b2",
            &["echo", "bind", "handle", "type", "gen"],
        );
        let api_source =
            generate_host_client(&manifest, "echo", "HostApiClient").expect("generate main client");
        let kernel_named =
            generate_host_client(&manifest, "echo", "kernel").expect("generate kernel-named client");
        let payload_named = generate_host_client(&manifest, "echo", "payload")
            .expect("generate payload-named client");

        let project = TempHostCrate::new();
        let wasm_path = project.directory.join("fixture.wasm");
        fs::write(&wasm_path, support::component("")).expect("write fixture wasm");

        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        fs::write(
            project.directory.join("Cargo.toml"),
            format!(
                r#"
[package]
name = "generated-host-client-test"
version = "0.1.0"
edition = "2024"
[workspace]
[dependencies]
ostler = {{ path = {:?}, default-features = false }}
futures = "0.3"
semver = "1"
"#,
                root
            ),
        )
        .expect("write Cargo.toml");

        fs::write(project.directory.join("src/host_api.rs"), api_source).expect("write host_api");
        fs::write(project.directory.join("src/kernel_named.rs"), kernel_named)
            .expect("write kernel_named");
        fs::write(
            project.directory.join("src/payload_named.rs"),
            payload_named,
        )
        .expect("write payload_named");
        fs::write(
            project.directory.join("src/lib.rs"),
            r#"
mod host_api;
mod kernel_named;
mod payload_named;

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, fs};

    use futures::executor::block_on;
    use ostler::{
        CommandDecl, Error, HostClient, InstanceSpec, Kernel, Limits, Manifest,
        ProvidedCapability,
    };
    use semver::Version;

    use crate::{
        host_api::HostApiClient,
        kernel_named::kernel as KernelNamedClient,
        payload_named::payload as PayloadNamedClient,
    };

    fn manifest(id: &str, version: &str) -> Manifest {
        let commands = ["echo", "bind", "handle", "type", "gen"]
            .into_iter()
            .map(|name| (name.to_owned(), CommandDecl::default()))
            .collect();
        Manifest {
            id: id.into(),
            version: Version::new(1, 0, 0),
            provides: BTreeMap::from([(
                "echo".into(),
                ProvidedCapability {
                    version: Version::parse(version).unwrap(),
                    commands,
                },
            )]),
            dependencies: BTreeMap::new(),
        }
    }

    fn drive<T>(kernel: &mut Kernel, op: ostler::Operation<T>) -> ostler::Result<T> {
        block_on(async { futures::join!(kernel.drive(), op.wait()).1 })
    }

    #[test]
    fn generated_host_client_binds_and_invokes_host_and_wasm_instances() {
        assert_eq!(HostApiClient::CAPABILITY, "echo");
        assert_eq!(HostApiClient::VERSION, "1.2.3-rc.1+b2");

        let mut kernel = Kernel::new(Limits::default()).unwrap();
        let host_id = kernel
            .register_host(
                "native-echo",
                manifest("native-echo", "1.2.3-rc.1+b2"),
                |_cap: &str, method: &str, payload: &[u8]| {
                    Ok(format!("{method}:{}", String::from_utf8_lossy(payload)).into_bytes())
                },
            )
            .unwrap();

        let client = <HostApiClient as HostClient>::bind(&kernel, host_id).unwrap();
        let cloned = client.clone();
        assert!(!format!("{cloned:?}").is_empty());
        let raw_op = kernel
            .submit(HostClient::handle(&client), "echo", b"raw".to_vec())
            .unwrap();
        assert_eq!(drive(&mut kernel, raw_op).unwrap(), b"echo:raw");

        let op = client.echo(&mut kernel, b"hello".to_vec()).unwrap();
        assert_eq!(drive(&mut kernel, op).unwrap(), b"echo:hello");
        let op = client.bind(&mut kernel, b"cmd".to_vec()).unwrap();
        assert_eq!(drive(&mut kernel, op).unwrap(), b"bind:cmd");
        let op = client.handle(&mut kernel, b"cmd".to_vec()).unwrap();
        assert_eq!(drive(&mut kernel, op).unwrap(), b"handle:cmd");
        let op = client.r#type(&mut kernel, b"kw".to_vec()).unwrap();
        assert_eq!(drive(&mut kernel, op).unwrap(), b"type:kw");
        let op = client.r#gen(&mut kernel, b"kw".to_vec()).unwrap();
        assert_eq!(drive(&mut kernel, op).unwrap(), b"gen:kw");

        // Clients named `kernel` and `payload` must compile and bind cleanly without
        // colliding with method parameter names in the value namespace.
        let kernel_named = <KernelNamedClient as HostClient>::bind(&kernel, host_id).unwrap();
        let op = kernel_named.echo(&mut kernel, b"k".to_vec()).unwrap();
        assert_eq!(drive(&mut kernel, op).unwrap(), b"echo:k");
        let payload_named = <PayloadNamedClient as HostClient>::bind(&kernel, host_id).unwrap();
        let op = payload_named.echo(&mut kernel, b"p".to_vec()).unwrap();
        assert_eq!(drive(&mut kernel, op).unwrap(), b"echo:p");

        // Bind and invoke a real Wasm instance with the same generated client.
        let wasm_bytes = fs::read(env!("FIXTURE_WASM_PATH")).unwrap();
        let artifact = kernel
            .install(manifest("wasm-echo", "1.2.3-rc.1+b2"), &wasm_bytes)
            .unwrap();
        let activate_op = kernel
            .activate(vec![InstanceSpec::new("wasm-echo", artifact)])
            .unwrap();
        let wasm_id = drive(&mut kernel, activate_op).unwrap()[0];
        let wasm_client = <HostApiClient as HostClient>::bind(&kernel, wasm_id).unwrap();
        let op = wasm_client.echo(&mut kernel, b"from-wasm".to_vec()).unwrap();
        assert_eq!(drive(&mut kernel, op).unwrap(), b"from-wasm");

        // Mismatched version fails with Error::Incompatible.
        let wrong_version = kernel
            .register_host(
                "wrong-ver",
                manifest("wrong-ver", "1.2.3-rc.1+b3"),
                |_cap: &str, _method: &str, payload: &[u8]| Ok(payload.to_vec()),
            )
            .unwrap();
        assert_eq!(
            <HostApiClient as HostClient>::bind(&kernel, wrong_version).unwrap_err(),
            Error::Incompatible("echo".into())
        );

        // Stopped instance with mismatched version prioritizes NotReady, and stale client
        // calls return Revoked.
        let stop_wrong = kernel.stop(wrong_version).unwrap();
        drive(&mut kernel, stop_wrong).unwrap();
        assert_eq!(
            <HostApiClient as HostClient>::bind(&kernel, wrong_version).unwrap_err(),
            Error::NotReady
        );

        let stop_host = kernel.stop(host_id).unwrap();
        drive(&mut kernel, stop_host).unwrap();
        assert_eq!(
            client.echo(&mut kernel, b"stale".to_vec()).unwrap_err(),
            Error::Revoked
        );
    }
}
"#,
        )
        .expect("write lib.rs");

        let output = support::cargo_command()
            .current_dir(&project.directory)
            .env("FIXTURE_WASM_PATH", &wasm_path)
            .args(["test", "--offline", "--target-dir"])
            .arg(&project.build)
            .output()
            .expect("run generated host client crate tests");
        assert!(
            output.status.success(),
            "generated host client crate failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
