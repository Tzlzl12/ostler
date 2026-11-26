mod fixtures;

use std::{fs, process::Stdio};

use fixtures::{
    TempDir, call, cleanup_runtime, cli, config, copy_package, failure, output, package_core,
    success, uppercase_runtime, with_stdin,
};
use serde_json::{Value, json};

fn generate_client_manifest(directory: &TempDir) {
    let text = r#"
id = "client-fixture"
version = "9.8.7"

[provides."example:counter"]
version = "2.3.4"
[provides."example:counter".commands.increment]
dependencies = []

[provides."example:other"]
version = "5.6.7"
[provides."example:other".commands.reset]
dependencies = []
"#;
    fs::write(directory.path().join("plugin.toml"), text).unwrap();
}

fn generate_client_command(directory: &TempDir) -> std::process::Command {
    let mut command = cli(directory.path());
    command.args([
        "generate-client",
        ".",
        "--capability",
        "example:counter",
        "--client-name",
        "CounterClient",
        "--output",
        "counter.rs",
    ]);
    command
}

#[test]
fn generate_client_writes_selected_capability_and_version_without_wasm() {
    let directory = TempDir::new("generate-client-selected");
    generate_client_manifest(&directory);
    let generated = output(&mut generate_client_command(&directory));
    success(&generated);
    assert_eq!(generated.stdout, b"counter.rs\n");
    // Compile the actual CLI output in a separate guest with only an SDK
    // dependency. A wrong capability, method or client name breaks this consumer.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    fs::create_dir(directory.path().join("src")).unwrap();
    fs::write(
        directory.path().join("Cargo.toml"),
        format!(
            r#"
[package]
name = "cli-generated-consumer"
version = "0.1.0"
edition = "2024"
[workspace]
[lib]
crate-type = ["cdylib"]
[dependencies]
kernel-sdk = {{ path = {:?} }}
"#,
            root.join("sdk")
        ),
    )
    .unwrap();
    fs::write(
        directory.path().join("src/lib.rs"),
        r#"
        #[path = "../counter.rs"]
        mod counter_api;
        #[kernel_sdk::plugin(api_version="1.0.0")]
        mod consumer {
            #[provider]
            struct Caller {
                #[require]
                counter: crate::counter_api::CounterClient,
            }
            #[export]
            impl Caller {
                pub fn run(&self, p: &[u8]) -> Result<Vec<u8>, kernel_sdk::CallError> {
                    self.counter.increment(p)
                }
            }
        }
    "#,
    )
    .unwrap();
    let target = root.parent().unwrap().join("target/authoring-build");
    let compiled = std::process::Command::new("cargo")
        .current_dir(directory.path())
        .env("CARGO_BUILD_JOBS", "1")
        .args([
            "build",
            "--offline",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
            "--target-dir",
        ])
        .arg(&target)
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let core = fs::read(target.join("wasm32-unknown-unknown/release/cli_generated_consumer.wasm"))
        .unwrap();
    let consumer = ostler::Manifest::from_wasm(&core).unwrap();
    assert_eq!(consumer.dependencies["counter"].id, "example:counter");
    assert_eq!(
        consumer.dependencies["counter"].version.to_string(),
        "2.3.4"
    );
    assert!(!directory.path().join("plugin.wasm").exists());
}

#[test]
fn generate_client_rejects_unknown_capability_and_illegal_names_without_output() {
    let directory = TempDir::new("generate-client-invalid");
    generate_client_manifest(&directory);
    for (capability, name) in [
        ("example:missing", "CounterClient"),
        ("example:counter", "not-a-type"),
        ("example:counter", "Self"),
        ("example:counter", "r#CounterClient"),
    ] {
        let rejected = output(cli(directory.path()).args([
            "generate-client",
            ".",
            "--capability",
            capability,
            "--client-name",
            name,
            "--output",
            "counter.rs",
        ]));
        failure(&rejected, 1);
        assert!(!directory.path().join("counter.rs").exists());
    }
}

#[test]
fn generate_client_rejects_invalid_declaration_without_output() {
    let directory = TempDir::new("generate-client-declaration");
    generate_client_manifest(&directory);
    let path = directory.path().join("plugin.toml");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        text.replacen("dependencies = []", "dependencies = [\"missing\"]", 1),
    )
    .unwrap();
    let rejected = output(&mut generate_client_command(&directory));
    failure(&rejected, 1);
    assert!(!directory.path().join("counter.rs").exists());
}

#[test]
fn generate_client_requires_all_flags_before_io() {
    let directory = TempDir::new("generate-client-required");
    let flags = [
        ("--capability", "example:counter"),
        ("--client-name", "CounterClient"),
        ("--output", "counter.rs"),
    ];
    for missing in 0..flags.len() {
        let mut command = cli(directory.path());
        command.args(["generate-client", "."]);
        for (index, (flag, value)) in flags.iter().enumerate() {
            if index != missing {
                command.args([*flag, *value]);
            }
        }
        failure(&output(&mut command), 2);
        assert!(!directory.path().join("counter.rs").exists());
    }
}

#[test]
fn generate_client_preserves_existing_output() {
    let directory = TempDir::new("generate-client-existing");
    generate_client_manifest(&directory);
    let path = directory.path().join("counter.rs");
    fs::write(&path, b"keep this existing file\n").unwrap();
    failure(&output(&mut generate_client_command(&directory)), 1);
    assert_eq!(fs::read(path).unwrap(), b"keep this existing file\n");
}

#[test]
fn generate_client_does_not_create_missing_parent_directories() {
    let directory = TempDir::new("generate-client-parent");
    generate_client_manifest(&directory);
    let rejected = output(cli(directory.path()).args([
        "generate-client",
        ".",
        "--capability",
        "example:counter",
        "--client-name",
        "CounterClient",
        "--output",
        "missing/counter.rs",
    ]));
    failure(&rejected, 1);
    assert!(!directory.path().join("missing").exists());
}

#[test]
fn generate_client_rejects_unrepresentable_method_without_output() {
    let directory = TempDir::new("generate-client-method");
    generate_client_manifest(&directory);
    let path = directory.path().join("plugin.toml");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        text.replace(".commands.increment]", ".commands.not-a-method]"),
    )
    .unwrap();
    failure(&output(&mut generate_client_command(&directory)), 1);
    assert!(!directory.path().join("counter.rs").exists());
}

fn uppercase_manifest() -> Value {
    json!({
        "id": "example-uppercase",
        "version": "0.1.0",
        "provides": {
            "example:uppercase": {
                "version": "1.0.0",
                "commands": { "convert": { "dependencies": [] } },
            },
        },
        "dependencies": {},
    })
}

fn greeter_manifest() -> Value {
    json!({
        "id": "example:greeter",
        "version": "0.1.0",
        "provides": {
            "example:greeter": {
                "version": "1.0.0",
                "commands": { "greet": { "dependencies": ["uppercase"] } },
            },
        },
        "dependencies": {
            "uppercase": {
                "id": "example:uppercase",
                "version": "1.0.0",
                "optional": false,
            },
        },
    })
}

#[test]
fn package_is_immediately_callable_from_an_explicit_new_directory() {
    let directory = TempDir::new("new-package");
    let package = directory.path().join("deployed");
    let packaged = output(
        cli(directory.path())
            .arg("package")
            .arg(package_core())
            .arg("--out-dir")
            .arg(&package),
    );
    success(&packaged);
    let mut entries: Vec<_> = fs::read_dir(&package)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    entries.sort();
    assert_eq!(entries, ["plugin.toml", "plugin.wasm"]);

    let config = config(
        directory.path(),
        &["deployed"],
        &[("echoer", "cleanup-fixture")],
        "echoer",
        None,
    );
    // Runtime package paths are relative to the config, not this process cwd.
    let elsewhere = TempDir::new("unrelated-cwd");
    let response = output(
        call(elsewhere.path(), &config, "echoer", "echo", "echo").args(["--data", "Straße"]),
    );
    success(&response);
    assert_eq!(response.stdout, "Straße".as_bytes());
}

#[test]
fn package_honors_an_explicit_output_directory() {
    let directory = TempDir::new("explicit-package");
    let packaged = output(
        cli(directory.path())
            .arg("package")
            .arg(package_core())
            .args(["--out-dir", "deployed"]),
    );
    success(&packaged);
    assert!(!directory.path().join("plugin.wasm").exists());
    assert!(!directory.path().join("plugin.toml").exists());
    let package = directory.path().join("deployed");
    let manifest =
        ostler::Manifest::parse(&fs::read_to_string(package.join("plugin.toml")).unwrap()).unwrap();
    let wasm = fs::read(package.join("plugin.wasm")).unwrap();
    assert_eq!(ostler::Manifest::from_wasm(&wasm).unwrap(), manifest);
    assert_eq!(manifest.id, "cleanup-fixture");
}

#[test]
fn package_requires_an_output_directory() {
    let directory = TempDir::new("required-package-output");
    let rejected = output(cli(directory.path()).arg("package").arg("unused.core.wasm"));
    assert_eq!(rejected.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("--out-dir"));
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[test]
fn package_rejects_an_existing_output_directory_without_changing_it() {
    let directory = TempDir::new("existing-package-output");
    let package = directory.path().join("deployed");
    fs::create_dir(&package).unwrap();
    fs::write(package.join("unrelated"), b"preserved").unwrap();
    let rejected = output(
        cli(directory.path())
            .arg("package")
            .arg(package_core())
            .arg("--out-dir")
            .arg(&package),
    );
    failure(&rejected, 1);
    assert_eq!(fs::read(package.join("unrelated")).unwrap(), b"preserved");
    assert_eq!(fs::read_dir(&package).unwrap().count(), 1);
}

#[test]
fn fixed_packages_expose_real_declarations_and_greeter_calls_uppercase() {
    let directory = TempDir::new("dependency-packages");
    let packages = directory.path().join("packages");
    fs::create_dir(&packages).unwrap();
    let greeter = packages.join("welcome");
    let uppercase = packages.join("formatter");
    copy_package("greeter", &greeter);
    copy_package("uppercase", &uppercase);

    for (package, expected) in [
        (&greeter, greeter_manifest()),
        (&uppercase, uppercase_manifest()),
    ] {
        let inspected = output(
            cli(directory.path())
                .arg("inspect")
                .arg(package)
                .arg("--json"),
        );
        success(&inspected);
        assert_eq!(
            serde_json::from_slice::<Value>(&inspected.stdout).unwrap(),
            expected
        );
    }

    let config = config(
        directory.path(),
        &["packages/welcome", "packages/formatter"],
        &[
            ("welcome", "example:greeter"),
            ("formatter", "example-uppercase"),
        ],
        "welcome",
        None,
    );
    let payload = "Straße\n世界";
    let input = directory.path().join("payload.bin");
    fs::write(&input, payload.as_bytes()).unwrap();
    for mode in ["data", "file", "stdin"] {
        let mut command = call(
            directory.path(),
            &config,
            "welcome",
            "example:greeter",
            "greet",
        );
        let response = match mode {
            "data" => output(command.args(["--data", payload])),
            "file" => output(command.arg("--input-file").arg(&input)),
            "stdin" => with_stdin(command.arg("--stdin"), payload.as_bytes()),
            _ => unreachable!(),
        };
        success(&response);
        assert_eq!(
            response.stdout,
            "Hello, STRASSE\n世界!".as_bytes(),
            "{mode}"
        );
    }

    // An open, nonempty stdin must not become an implicit input source.
    let response = output(
        call(
            directory.path(),
            &config,
            "welcome",
            "example:greeter",
            "greet",
        )
        .stdin(Stdio::from(fs::File::open(&input).unwrap())),
    );
    success(&response);
    assert_eq!(response.stdout, b"Hello, !");
}

#[test]
fn input_sources_are_pairwise_exclusive_argument_errors() {
    let directory = TempDir::new("conflicting-input");
    // No guest build or valid config is needed: clap rejects these before I/O.
    let config = directory.path().join("missing-runtime.toml");
    for sources in [
        vec!["--data", "text", "--input-file", "missing-input"],
        vec!["--data", "text", "--stdin"],
        vec!["--input-file", "missing-input", "--stdin"],
    ] {
        let rejected = output(
            call(
                directory.path(),
                &config,
                "formatter",
                "example:uppercase",
                "convert",
            )
            .args(sources),
        );
        failure(&rejected, 2);
    }
}

#[test]
fn inspect_only_validates_declarations_and_keeps_bad_manifest_diagnostics_off_stdout() {
    let directory = TempDir::new("declaration-only");
    let manifest: ostler::Manifest = serde_json::from_value(uppercase_manifest()).unwrap();
    fs::write(
        directory.path().join("plugin.toml"),
        toml::to_string(&manifest).unwrap(),
    )
    .unwrap();
    // No Wasm is present: inspect is explicitly not a runnable-package proof.
    let inspected = output(cli(directory.path()).args(["inspect", ".", "--json"]));
    success(&inspected);
    assert_eq!(
        serde_json::from_slice::<Value>(&inspected.stdout).unwrap(),
        uppercase_manifest(),
    );

    fs::write(directory.path().join("plugin.toml"), "[unfinished\n").unwrap();
    let rejected = output(cli(directory.path()).args(["inspect", ".", "--json"]));
    failure(&rejected, 1);
}

#[test]
fn unknown_capabilities_methods_instances_and_guest_errors_are_operation_failures() {
    let directory = TempDir::new("call-failures");
    let config = uppercase_runtime(directory.path(), None);
    for (instance, capability, method) in [
        ("formatter", "unknown\u{1b}\tcapability", "convert"),
        ("formatter", "example:uppercase", "unknown\rmethod"),
        ("missing", "example:uppercase", "convert"),
    ] {
        let rejected = output(
            call(directory.path(), &config, instance, capability, method).args(["--data", "rust"]),
        );
        failure(&rejected, 1);
    }

    // The real uppercase guest rejects invalid UTF-8 in its convert method.
    let input = directory.path().join("invalid-utf8.bin");
    fs::write(&input, [0xff, 0xfe]).unwrap();
    let rejected = output(
        call(
            directory.path(),
            &config,
            "formatter",
            "example:uppercase",
            "convert",
        )
        .arg("--input-file")
        .arg(&input),
    );
    failure(&rejected, 1);
}

#[test]
fn every_input_source_obeys_the_configured_payload_limit() {
    let directory = TempDir::new("small-payload-limit");
    let config = uppercase_runtime(directory.path(), Some(4));
    let input = directory.path().join("payload.bin");
    for payload in ["rust", "rust!"] {
        fs::write(&input, payload).unwrap();
        for mode in ["data", "file", "stdin"] {
            let mut command = call(
                directory.path(),
                &config,
                "formatter",
                "example:uppercase",
                "convert",
            );
            let response = match mode {
                "data" => output(command.args(["--data", payload])),
                "file" => output(command.arg("--input-file").arg(&input)),
                "stdin" => with_stdin(command.arg("--stdin"), payload.as_bytes()),
                _ => unreachable!(),
            };
            if payload == "rust" {
                success(&response);
                assert_eq!(response.stdout, b"RUST", "{mode}");
            } else {
                failure(&response, 1);
            }
        }
    }
}

#[test]
fn a_configured_limit_above_the_library_default_is_not_replaced_by_a_cli_default() {
    let directory = TempDir::new("large-payload-limit");
    let size = ostler::Limits::default().max_payload_bytes + 1;
    // Echo isolates payload admission from the uppercase guest's computation budget.
    let config = cleanup_runtime(directory.path(), false);
    let mut document: Value = toml::from_str(&fs::read_to_string(&config).unwrap()).unwrap();
    document["limits"] = json!({ "max_payload_bytes": size });
    fs::write(&config, toml::to_string(&document).unwrap()).unwrap();
    let input = directory.path().join("payload.bin");
    fs::write(&input, vec![b'a'; size]).unwrap();
    let response = output(
        call(directory.path(), &config, "echoer", "echo", "echo")
            .arg("--input-file")
            .arg(&input),
    );
    success(&response);
    assert_eq!(response.stdout, vec![b'a'; size]);
}

#[test]
fn real_guest_stop_errors_prevent_success_after_an_otherwise_successful_binary_call() {
    let directory = TempDir::new("cleanup-boundary");
    let payload = [0, 1, b'\n', 0xff];
    let input = directory.path().join("payload.bin");
    fs::write(&input, payload).unwrap();
    for (name, stop_error) in [("normal", false), ("stop-error", true)] {
        let runtime = directory.path().join(name);
        fs::create_dir(&runtime).unwrap();
        let config = cleanup_runtime(&runtime, stop_error);
        let response = output(
            call(&runtime, &config, "echoer", "echo", "echo")
                .arg("--input-file")
                .arg(&input),
        );
        if stop_error {
            failure(&response, 1);
        } else {
            success(&response);
            assert_eq!(response.stdout, payload);
        }
    }
}
