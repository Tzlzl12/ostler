mod fixtures;

use std::{fs, process::Stdio};

use fixtures::{
    TempDir, call, cleanup_runtime, cli, config, example_cores, failure, output, package, success,
    uppercase_runtime, with_stdin,
};
use serde_json::{Value, json};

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
        "id": "example-greeter",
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
fn package_defaults_to_cwd_and_is_immediately_callable_without_moving_files() {
    let directory = TempDir::new("default-package");
    let packaged = output(
        cli(directory.path())
            .arg("package")
            .arg(&example_cores().uppercase),
    );
    success(&packaged);
    let mut entries: Vec<_> = fs::read_dir(directory.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    entries.sort();
    assert_eq!(entries, ["plugin.toml", "plugin.wasm"]);

    let config = config(
        directory.path(),
        &["."],
        &[("formatter", "example-uppercase")],
        "formatter",
        None,
    );
    // Runtime package paths are relative to the config, not this process cwd.
    let elsewhere = TempDir::new("unrelated-cwd");
    let response = output(
        call(
            elsewhere.path(),
            &config,
            "formatter",
            "example:uppercase",
            "convert",
        )
        .args(["--data", "Straße"]),
    );
    success(&response);
    assert_eq!(response.stdout, b"STRASSE");
}

#[test]
fn explicit_packages_expose_real_declarations_and_greeter_calls_uppercase() {
    let directory = TempDir::new("dependency-packages");
    let packages = directory.path().join("packages");
    fs::create_dir(&packages).unwrap();
    let greeter = packages.join("welcome");
    let uppercase = packages.join("formatter");
    package(&example_cores().greeter, &greeter);
    package(&example_cores().uppercase, &uppercase);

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
            ("welcome", "example-greeter"),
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
    let manifest: kernel::Manifest = serde_json::from_value(uppercase_manifest()).unwrap();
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
    let size = kernel::Limits::default().max_payload_bytes + 1;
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
