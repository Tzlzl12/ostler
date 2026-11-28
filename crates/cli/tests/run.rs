#[allow(dead_code)]
mod fixtures;

use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    process::Stdio,
};

use fixtures::{TempDir, cli, copy_package, failure, output, package_core, success, with_stdin};
use ostler::{CommandDecl, Manifest, PluginPackager, ProvidedCapability};
use serde_json::{Value, json};
use wasm_encoder::{CustomSection, Encode, Section};

fn package_echo_fixture(
    workspace: &Path, label: &str, id: &str, version: &str, capabilities: &[(&str, &str)],
) -> std::path::PathBuf {
    let annotated = package_core();
    let raw_core_path = annotated
        .parent()
        .expect("build dir")
        .join("wasm32-unknown-unknown/debug/kernel_test_fixture.wasm");
    let mut core = fs::read(&raw_core_path).expect("read unannotated fixture core");
    let provides = capabilities
        .iter()
        .map(|(cap, cap_ver)| {
            (
                (*cap).to_owned(),
                ProvidedCapability {
                    version: cap_ver.parse().expect("cap semver"),
                    commands: BTreeMap::from([("echo".to_owned(), CommandDecl::default())]),
                },
            )
        })
        .collect();
    let manifest = Manifest {
        id: id.into(),
        version: version.parse().expect("pkg semver"),
        provides,
        dependencies: BTreeMap::new(),
    };
    let section = CustomSection {
        name: "kernel.plugin.manifest.v1".into(),
        data: toml::to_string(&manifest).unwrap().into_bytes().into(),
    };
    core.push(section.id());
    section.encode(&mut core);
    let temp_core = workspace.join(format!("{label}.core.wasm"));
    fs::write(&temp_core, core).unwrap();
    let out_dir = workspace.join(label);
    PluginPackager::default()
        .package(&temp_core, &out_dir)
        .expect("package echo fixture");
    fs::remove_file(&temp_core).unwrap();
    out_dir
}

#[test]
fn run_lazily_assembles_dependencies_ignores_unselected_without_wasm_and_disambiguates_versions() {
    let workspace = TempDir::new("run-lazy-and-versions");
    let scan = workspace.path().join("plugins");
    fs::create_dir(&scan).unwrap();

    // A -> B dependency pair: greeter depends on uppercase.
    copy_package("greeter", &scan.join("greeter"));
    copy_package("uppercase", &scan.join("uppercase"));

    // Unrelated candidate C with valid plugin.toml and NO plugin.wasm must never be loaded.
    let unrelated = scan.join("unrelated");
    fs::create_dir(&unrelated).unwrap();
    fs::write(
        unrelated.join("plugin.toml"),
        r#"
id = "example:unused"
version = "1.0.0"

[provides."example:unused"]
version = "1.0.0"
[provides."example:unused".commands.noop]
dependencies = []
"#,
    )
    .unwrap();

    // Two versions of the same package ID providing the same capability & method.
    package_echo_fixture(
        &scan,
        "echo-v1",
        "example:echo",
        "1.0.0",
        &[("example:echo", "1.0.0")],
    );
    package_echo_fixture(
        &scan,
        "echo-v2",
        "example:echo",
        "2.0.0",
        &[("example:echo", "1.0.0")],
    );

    let cfg = workspace.path().join("tools.toml");
    fs::write(&cfg, "format_version = 1\nplugin_dirs = [\"./plugins\"]\n").unwrap();

    // Calling A (`example:greeter`) must still allow B (`uppercase`) in assembly while
    // skipping C (`unrelated` without wasm).
    let greet = output(cli(workspace.path()).args([
        "run",
        "--tool-config",
        "tools.toml",
        "--capability",
        "example:greeter",
        "--method",
        "greet",
        "--data",
        "Ada",
    ]));
    success(&greet);
    assert_eq!(greet.stdout, b"Hello, ADA!");

    // Ambiguous across 1.0.0 and 2.0.0 when --plugin-version is omitted.
    let ambiguous = output(cli(workspace.path()).args([
        "run",
        "--tool-config",
        "tools.toml",
        "--capability",
        "example:echo",
        "--method",
        "echo",
        "--plugin",
        "example:echo",
        "--data",
        "hi",
    ]));
    failure(&ambiguous, 1);
    let err_text = String::from_utf8_lossy(&ambiguous.stderr);
    assert!(err_text.contains("1.0.0"), "{err_text}");
    assert!(err_text.contains("2.0.0"), "{err_text}");

    // Disambiguated with --plugin + --plugin-version succeeds.
    let exact = output(cli(workspace.path()).args([
        "run",
        "--tool-config",
        "tools.toml",
        "--capability",
        "example:echo",
        "--method",
        "echo",
        "--plugin",
        "example:echo",
        "--plugin-version",
        "2.0.0",
        "--data",
        "exact-v2",
    ]));
    success(&exact);
    assert_eq!(exact.stdout, b"exact-v2");
}

#[test]
fn run_json_params_validate_before_wasm_and_match_across_arg_json_input_and_interactive() {
    let workspace = TempDir::new("run-json-params");

    let commands_toml = r#"
format_version = 1

[capabilities."example:device"]
version = "1.0.0"

[capabilities."example:device".commands.echo]
summary = "Connect to a target device"
input = "json"
output = "json"

[[capabilities."example:device".commands.echo.params]]
name = "host"
kind = "string"
required = true
help = "Device IP or hostname"

[[capabilities."example:device".commands.echo.params]]
name = "port"
kind = "integer"
default = 8080
help = "TCP port"

[[capabilities."example:device".commands.echo.params]]
name = "tls"
kind = "boolean"
"#;

    // 1. Target with valid manifest + commands.toml but NO plugin.wasm:
    //    parameter errors must fire BEFORE loading/compiling wasm, and must not read stdin.
    let no_wasm = workspace.path().join("no-wasm");
    fs::create_dir(&no_wasm).unwrap();
    fs::write(
        no_wasm.join("plugin.toml"),
        r#"
id = "example:device"
version = "1.0.0"

[provides."example:device"]
version = "1.0.0"
[provides."example:device".commands.echo]
dependencies = []
"#,
    )
    .unwrap();
    fs::write(no_wasm.join("commands.toml"), commands_toml).unwrap();
    let no_wasm_cfg = workspace.path().join("no-wasm.toml");
    fs::write(
        &no_wasm_cfg,
        "format_version = 1\npackages = [\"./no-wasm\"]\n",
    )
    .unwrap();

    let dummy_stdin = workspace.path().join("stdin.txt");
    fs::write(&dummy_stdin, b"should-never-be-read\n").unwrap();
    let missing_required = output(
        cli(workspace.path())
            .args([
                "run",
                "--tool-config",
                "no-wasm.toml",
                "--capability",
                "example:device",
                "--method",
                "echo",
            ])
            .stdin(Stdio::from(fs::File::open(&dummy_stdin).unwrap())),
    );
    failure(&missing_required, 1);
    let missing_err = String::from_utf8_lossy(&missing_required.stderr);
    assert!(missing_err.contains("host"), "{missing_err}");
    assert!(
        !missing_err.contains("plugin.wasm"),
        "parameter error must happen before reading wasm: {missing_err}"
    );

    for bad_args in [
        vec!["--arg", "host=127.0.0.1", "--arg", "unknown=1"],
        vec!["--arg", "host=a", "--arg", "host=b"],
        vec!["--arg", "host=127.0.0.1", "--arg", "port=not-a-number"],
        vec!["--arg", "host=127.0.0.1", "--arg", "tls=yes"],
        vec!["--arg", "no-equals-sign"],
        vec!["--json-input", r#"{"host":"127.0.0.1","unknown":1}"#],
        vec!["--json-input", r#"{"host":"127.0.0.1","port":"8080"}"#],
        vec!["--json-input", r#"{"host":"127.0.0.1","port":80.5}"#],
        vec!["--json-input", r#"{}"#],
        vec!["--json-input", r#"[]"#],
        vec!["--data", "raw-not-allowed"],
    ] {
        let mut cmd = cli(workspace.path());
        cmd.args([
            "run",
            "--tool-config",
            "no-wasm.toml",
            "--capability",
            "example:device",
            "--method",
            "echo",
        ]);
        cmd.args(&bad_args);
        let rejected = output(&mut cmd);
        failure(&rejected, 1);
        let stderr = String::from_utf8_lossy(&rejected.stderr);
        assert!(
            !stderr.contains("plugin.wasm"),
            "input error for {bad_args:?} must happen before reading wasm: {stderr}"
        );
    }

    // 2. Real runnable echo package verifying --arg, --json-input, and --interactive
    //    produce byte-for-byte identical payloads.
    let live_pkg = package_echo_fixture(
        workspace.path(),
        "live-device",
        "example:device",
        "1.0.0",
        &[("example:device", "1.0.0")],
    );
    fs::write(live_pkg.join("commands.toml"), commands_toml).unwrap();
    let live_cfg = workspace.path().join("live.toml");
    fs::write(
        &live_cfg,
        "format_version = 1\npackages = [\"./live-device\"]\n",
    )
    .unwrap();

    let via_arg = output(cli(workspace.path()).args([
        "run",
        "--tool-config",
        "live.toml",
        "--capability",
        "example:device",
        "--method",
        "echo",
        "--arg",
        "host=123",
        "--arg",
        "tls=true",
    ]));
    success(&via_arg);
    assert_eq!(
        serde_json::from_slice::<Value>(&via_arg.stdout).unwrap(),
        json!({ "host": "123", "port": 8080, "tls": true })
    );

    // Split on first '=' only: value containing '=' is preserved verbatim.
    let eq_value = output(cli(workspace.path()).args([
        "run",
        "--tool-config",
        "live.toml",
        "--capability",
        "example:device",
        "--method",
        "echo",
        "--arg",
        "host=a=b=c",
    ]));
    success(&eq_value);
    assert_eq!(
        serde_json::from_slice::<Value>(&eq_value.stdout).unwrap(),
        json!({ "host": "a=b=c", "port": 8080 })
    );

    let via_json = output(cli(workspace.path()).args([
        "run",
        "--tool-config",
        "live.toml",
        "--capability",
        "example:device",
        "--method",
        "echo",
        "--json-input",
        r#"{"host":"123","tls":true}"#,
    ]));
    success(&via_json);
    assert_eq!(via_json.stdout, via_arg.stdout);

    // Full interactive wizard: no --capability/--method/--arg provided; includes
    // invalid menu retry, empty required param retry, invalid integer retry, default Enter.
    let via_interactive = with_stdin(
        cli(workspace.path()).args(["run", "--tool-config", "live.toml", "--interactive"]),
        b"99\n1\n\n123\noops\n\ntrue\n",
    );
    success(&via_interactive);
    assert_eq!(via_interactive.stdout, via_arg.stdout);
    assert!(
        via_interactive
            .stderr
            .iter()
            .all(|byte| !byte.is_ascii_control() || *byte == b'\n')
    );

    // Partial --arg with --interactive only prompts for remaining params (`port`, `tls`).
    let partial_interactive = with_stdin(
        cli(workspace.path()).args([
            "run",
            "--tool-config",
            "live.toml",
            "--capability",
            "example:device",
            "--method",
            "echo",
            "--interactive",
            "--arg",
            "host=123",
        ]),
        b"\nfalse\n",
    );
    success(&partial_interactive);
    assert_eq!(
        serde_json::from_slice::<Value>(&partial_interactive.stdout).unwrap(),
        json!({ "host": "123", "port": 8080, "tls": false })
    );

    // Explicit --json-input in --interactive mode is treated as complete input without prompting.
    let incomplete_json_interactive = with_stdin(
        cli(workspace.path()).args([
            "run",
            "--tool-config",
            "live.toml",
            "--capability",
            "example:device",
            "--method",
            "echo",
            "--interactive",
            "--json-input",
            "{}",
        ]),
        b"should-not-prompt\n",
    );
    failure(&incomplete_json_interactive, 1);

    // EOF mid-prompt fails cleanly with empty stdout.
    let eof_interactive = with_stdin(
        cli(workspace.path()).args(["run", "--tool-config", "live.toml", "--interactive"]),
        b"1\n",
    );
    failure(&eof_interactive, 1);
}

#[test]
fn run_preserves_raw_binary_roundtrip_and_enforces_declared_output_encoding() {
    let workspace = TempDir::new("run-binary-and-output");
    let pkg = package_echo_fixture(
        workspace.path(),
        "codecs",
        "example:codecs",
        "1.0.0",
        &[
            ("test:undescribed", "1.0.0"),
            ("test:bytes", "1.0.0"),
            ("test:utf8-out", "1.0.0"),
            ("test:json-out", "1.0.0"),
            ("test:utf8-in", "1.0.0"),
        ],
    );
    fs::write(
        pkg.join("commands.toml"),
        r#"
format_version = 1

[capabilities."test:bytes"]
version = "1.0.0"
[capabilities."test:bytes".commands.echo]
input = "bytes"
output = "bytes"

[capabilities."test:utf8-out"]
version = "1.0.0"
[capabilities."test:utf8-out".commands.echo]
input = "bytes"
output = "utf8"

[capabilities."test:json-out"]
version = "1.0.0"
[capabilities."test:json-out".commands.echo]
input = "bytes"
output = "json"

[capabilities."test:utf8-in"]
version = "1.0.0"
[capabilities."test:utf8-in".commands.echo]
input = "utf8"
output = "utf8"
"#,
    )
    .unwrap();
    let cfg = workspace.path().join("codecs.toml");
    fs::write(&cfg, "format_version = 1\npackages = [\"./codecs\"]\n").unwrap();

    let binary_payload = [0x00u8, 0xff, 0xfe, b'\n', 0x42];
    let bin_file = workspace.path().join("payload.bin");
    fs::write(&bin_file, binary_payload).unwrap();

    // Non-UTF-8 binary payload roundtrips byte-for-byte on both undescribed and `bytes` commands.
    for cap in ["test:undescribed", "test:bytes"] {
        let from_file = output(cli(workspace.path()).args([
            "run",
            "--tool-config",
            "codecs.toml",
            "--capability",
            cap,
            "--method",
            "echo",
            "--input-file",
            "payload.bin",
        ]));
        success(&from_file);
        assert_eq!(from_file.stdout, binary_payload, "{cap} file");

        let from_stdin = with_stdin(
            cli(workspace.path()).args([
                "run",
                "--tool-config",
                "codecs.toml",
                "--capability",
                cap,
                "--method",
                "echo",
                "--stdin",
            ]),
            &binary_payload,
        );
        success(&from_stdin);
        assert_eq!(from_stdin.stdout, binary_payload, "{cap} stdin");

        // Passing --arg or --json-input to non-json/undescribed command must fail.
        for bad in [vec!["--arg", "k=v"], vec!["--json-input", "{}"]] {
            let rejected = output(
                cli(workspace.path())
                    .args([
                        "run",
                        "--tool-config",
                        "codecs.toml",
                        "--capability",
                        cap,
                        "--method",
                        "echo",
                    ])
                    .args(&bad),
            );
            failure(&rejected, 1);
        }
    }

    // Invalid UTF-8 output rejected with empty stdout.
    let bad_utf8_out = output(cli(workspace.path()).args([
        "run",
        "--tool-config",
        "codecs.toml",
        "--capability",
        "test:utf8-out",
        "--method",
        "echo",
        "--input-file",
        "payload.bin",
    ]));
    failure(&bad_utf8_out, 1);

    // Invalid JSON output rejected with empty stdout; valid JSON passes verbatim.
    let bad_json_out = output(cli(workspace.path()).args([
        "run",
        "--tool-config",
        "codecs.toml",
        "--capability",
        "test:json-out",
        "--method",
        "echo",
        "--data",
        "not-json",
    ]));
    failure(&bad_json_out, 1);

    let good_json_out = output(cli(workspace.path()).args([
        "run",
        "--tool-config",
        "codecs.toml",
        "--capability",
        "test:json-out",
        "--method",
        "echo",
        "--data",
        r#"{"ok":true}"#,
    ]));
    success(&good_json_out);
    assert_eq!(good_json_out.stdout, br#"{"ok":true}"#);

    // Invalid UTF-8 input to `input = "utf8"` rejected before execution.
    let bad_utf8_in = output(cli(workspace.path()).args([
        "run",
        "--tool-config",
        "codecs.toml",
        "--capability",
        "test:utf8-in",
        "--method",
        "echo",
        "--input-file",
        "payload.bin",
    ]));
    failure(&bad_utf8_in, 1);
}

#[test]
fn run_rejects_conflicting_or_missing_cli_flags_with_exit_code_2() {
    let workspace = TempDir::new("run-clap-errors");
    for args in [
        vec!["run"],
        vec!["run", "--tool-config", "missing.toml"],
        vec!["run", "--tool-config", "missing.toml", "--capability", "a"],
        vec!["run", "--tool-config", "missing.toml", "--method", "m"],
        vec![
            "run",
            "--tool-config",
            "missing.toml",
            "--capability",
            "a",
            "--method",
            "m",
            "--plugin-version",
            "1.0.0",
        ],
        vec![
            "run",
            "--tool-config",
            "missing.toml",
            "--capability",
            "a",
            "--method",
            "m",
            "--arg",
            "k=v",
            "--json-input",
            "{}",
        ],
        vec![
            "run",
            "--tool-config",
            "missing.toml",
            "--capability",
            "a",
            "--method",
            "m",
            "--arg",
            "k=v",
            "--data",
            "x",
        ],
        vec![
            "run",
            "--tool-config",
            "missing.toml",
            "--capability",
            "a",
            "--method",
            "m",
            "--json-input",
            "{}",
            "--stdin",
        ],
        vec![
            "run",
            "--tool-config",
            "missing.toml",
            "--interactive",
            "--stdin",
        ],
    ] {
        let rejected = output(cli(workspace.path()).args(&args));
        failure(&rejected, 2);
    }
}
