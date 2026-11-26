#[allow(dead_code)]
mod fixtures;

use std::fs;

use fixtures::{TempDir, cli, copy_package, failure, output, success};
use serde_json::{Value, json};

fn write_manifest(dir: &std::path::Path, content: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("plugin.toml"), content).unwrap();
}

#[test]
fn tools_discovers_sources_without_wasm_and_exports_json_schema_in_semver_order() {
    let workspace = TempDir::new("tools-discovery");
    let config_dir = workspace.path().join("cfg");
    let scan_root = workspace.path().join("scan");
    fs::create_dir_all(&config_dir).unwrap();
    fs::create_dir_all(&scan_root).unwrap();

    // Non-package directory without plugin.toml must be ignored during depth-1 scan,
    // even if a nested grandchild has a broken plugin.toml.
    let ignored = scan_root.join("notes/nested");
    fs::create_dir_all(&ignored).unwrap();
    fs::write(ignored.join("plugin.toml"), "[broken").unwrap();

    // Two versions of the same package ID (1.2.0 and 1.10.0) without any plugin.wasm,
    // testing SemVer ordering (1.2.0 < 1.10.0) and sidecar commands.toml export.
    let dev_v2 = scan_root.join("device-v1-2");
    write_manifest(
        &dev_v2,
        r#"
id = "example:device"
version = "1.2.0"

[provides."example:device"]
version = "1.0.0"
[provides."example:device".commands.connect]
dependencies = []
[provides."example:device".commands.raw-ping]
dependencies = []
"#,
    );
    fs::write(
        dev_v2.join("commands.toml"),
        r#"
format_version = 1

[capabilities."example:device"]
version = "1.0.0"

[capabilities."example:device".commands.connect]
summary = "Connect to a target device"
input = "json"
output = "utf8"

[[capabilities."example:device".commands.connect.params]]
name = "host"
kind = "string"
required = true
help = "Device IP or hostname"

[[capabilities."example:device".commands.connect.params]]
name = "port"
kind = "integer"
default = 8080
help = "TCP port"

[[capabilities."example:device".commands.connect.params]]
name = "tls"
kind = "boolean"
"#,
    )
    .unwrap();

    let dev_v10 = scan_root.join("device-v1-10");
    write_manifest(
        &dev_v10,
        r#"
id = "example:device"
version = "1.10.0"

[provides."example:device"]
version = "2.0.0"
[provides."example:device".commands.status]
dependencies = []
"#,
    );
    fs::write(
        dev_v10.join("commands.toml"),
        r#"
format_version = 1

[capabilities."example:device"]
version = "2.0.0"

[capabilities."example:device".commands.status]
input = "bytes"
output = "bytes"
"#,
    )
    .unwrap();

    // Indexed collection package (uppercase) + duplicate path in `packages` to verify
    // path-level deduplication of the same directory package.
    let dist_dir = workspace.path().join("dist");
    copy_package("uppercase", &dist_dir.join("uppercase"));
    let index = ostler::build_collection_index(
        &dist_dir,
        ["uppercase"],
        &ostler::CollectionLimits::default(),
    )
    .unwrap();
    fs::write(dist_dir.join("plugins.toml"), index).unwrap();
    // Remove plugin.wasm after indexing to prove `tools` never reads wasm bytes!
    fs::remove_file(dist_dir.join("uppercase/plugin.wasm")).unwrap();

    let tool_config = config_dir.join("ostler-tools.toml");
    fs::write(
        &tool_config,
        r#"
format_version = 1
plugin_dirs = ["../scan", "../scan"]
packages = ["../scan/device-v1-2"]
collections = ["../dist/plugins.toml", "../dist/plugins.toml"]
"#,
    )
    .unwrap();

    // Run from an unrelated working directory so relative paths in ToolConfig are proven
    // to resolve against the config file's directory.
    let unrelated_cwd = TempDir::new("tools-cwd");
    let json_out = output(
        cli(unrelated_cwd.path())
            .arg("tools")
            .arg("--tool-config")
            .arg(&tool_config)
            .arg("--json"),
    );
    success(&json_out);
    let parsed: Value = serde_json::from_slice(&json_out.stdout).unwrap();
    assert_eq!(
        parsed,
        json!({
            "tools": [
                {
                    "package_id": "example-uppercase",
                    "package_version": "0.1.0",
                    "capability": "example:uppercase",
                    "capability_version": "1.0.0",
                    "method": "convert",
                    "described": false,
                    "summary": null,
                    "input": null,
                    "output": null,
                    "input_schema": null,
                },
                {
                    "package_id": "example:device",
                    "package_version": "1.2.0",
                    "capability": "example:device",
                    "capability_version": "1.0.0",
                    "method": "connect",
                    "described": true,
                    "summary": "Connect to a target device",
                    "input": "json",
                    "output": "utf8",
                    "input_schema": {
                        "type": "object",
                        "properties": {
                            "host": {
                                "type": "string",
                                "description": "Device IP or hostname",
                            },
                            "port": {
                                "type": "integer",
                                "description": "TCP port",
                                "default": 8080,
                            },
                            "tls": {
                                "type": "boolean",
                            },
                        },
                        "required": ["host"],
                        "additionalProperties": false,
                    },
                },
                {
                    "package_id": "example:device",
                    "package_version": "1.2.0",
                    "capability": "example:device",
                    "capability_version": "1.0.0",
                    "method": "raw-ping",
                    "described": false,
                    "summary": null,
                    "input": null,
                    "output": null,
                    "input_schema": null,
                },
                {
                    "package_id": "example:device",
                    "package_version": "1.10.0",
                    "capability": "example:device",
                    "capability_version": "2.0.0",
                    "method": "status",
                    "described": true,
                    "summary": null,
                    "input": "bytes",
                    "output": "bytes",
                    "input_schema": null,
                },
            ]
        })
    );

    let text_out = output(
        cli(unrelated_cwd.path())
            .arg("tools")
            .arg("--tool-config")
            .arg(&tool_config),
    );
    success(&text_out);
    let rendered = String::from_utf8(text_out.stdout).unwrap();
    assert!(rendered.contains("example:device"));
    assert!(rendered.contains("connect"));
    assert!(rendered.contains("host"));
}

#[test]
fn tools_rejects_duplicate_package_identities_across_distinct_sources() {
    let workspace = TempDir::new("tools-conflict");
    let dist_dir = workspace.path().join("dist");
    copy_package("uppercase", &dist_dir.join("uppercase"));
    let index = ostler::build_collection_index(
        &dist_dir,
        ["uppercase"],
        &ostler::CollectionLimits::default(),
    )
    .unwrap();
    fs::write(dist_dir.join("plugins.toml"), index).unwrap();

    // Overlapping a directory source and an indexed collection source for the same
    // (package_id, package_version) must fail instead of silently picking one.
    let overlap_cfg = workspace.path().join("overlap.toml");
    fs::write(
        &overlap_cfg,
        r#"
format_version = 1
packages = ["./dist/uppercase"]
collections = ["./dist/plugins.toml"]
"#,
    )
    .unwrap();
    failure(
        &output(
            cli(workspace.path())
                .args(["tools", "--tool-config"])
                .arg(&overlap_cfg)
                .arg("--json"),
        ),
        1,
    );

    // Two distinct directories declaring the same (package_id, package_version) must also fail.
    copy_package("uppercase", &workspace.path().join("copy-b"));
    let dup_dir_cfg = workspace.path().join("dup-dir.toml");
    fs::write(
        &dup_dir_cfg,
        r#"
format_version = 1
packages = ["./dist/uppercase", "./copy-b"]
"#,
    )
    .unwrap();
    failure(
        &output(
            cli(workspace.path())
                .args(["tools", "--tool-config"])
                .arg(&dup_dir_cfg),
        ),
        1,
    );
}

#[test]
fn tools_validates_sidecar_against_authoritative_manifest_and_param_rules() {
    let workspace = TempDir::new("tools-validation");

    // Missing --tool-config is a CLI usage error (exit 2).
    failure(&output(cli(workspace.path()).arg("tools")), 2);

    // Invalid plugin.toml inside a scanned plugin_dirs child must fail, not be skipped.
    let bad_scan = workspace.path().join("bad-scan");
    write_manifest(&bad_scan.join("broken"), "[invalid\n");
    let bad_scan_cfg = workspace.path().join("bad-scan.toml");
    fs::write(
        &bad_scan_cfg,
        "format_version = 1\nplugin_dirs = [\"./bad-scan\"]\n",
    )
    .unwrap();
    failure(
        &output(
            cli(workspace.path())
                .args(["tools", "--tool-config"])
                .arg(&bad_scan_cfg),
        ),
        1,
    );

    // Indexed collection snapshot is authoritative even if on-disk plugin.toml was edited later.
    let indexed_dir = workspace.path().join("indexed");
    copy_package("uppercase", &indexed_dir.join("uppercase"));
    let index = ostler::build_collection_index(
        &indexed_dir,
        ["uppercase"],
        &ostler::CollectionLimits::default(),
    )
    .unwrap();
    fs::write(indexed_dir.join("plugins.toml"), index).unwrap();
    // Mutate on-disk plugin.toml to capability version 9.9.9 and write commands.toml for 9.9.9:
    // because the collection snapshot still declares 1.0.0, validation must reject commands.toml!
    let mutated = fs::read_to_string(indexed_dir.join("uppercase/plugin.toml"))
        .unwrap()
        .replace("1.0.0", "9.9.9");
    fs::write(indexed_dir.join("uppercase/plugin.toml"), mutated).unwrap();
    fs::write(
        indexed_dir.join("uppercase/commands.toml"),
        r#"
format_version = 1
[capabilities."example:uppercase"]
version = "9.9.9"
[capabilities."example:uppercase".commands.convert]
input = "utf8"
output = "utf8"
"#,
    )
    .unwrap();
    let stale_index_cfg = workspace.path().join("stale-index.toml");
    fs::write(
        &stale_index_cfg,
        "format_version = 1\ncollections = [\"./indexed/plugins.toml\"]\n",
    )
    .unwrap();
    failure(
        &output(
            cli(workspace.path())
                .args(["tools", "--tool-config"])
                .arg(&stale_index_cfg),
        ),
        1,
    );

    // Check sidecar schema errors: unknown capability, version mismatch, unknown method,
    // params on non-json input, duplicate param name, default on required=true, wrong default type.
    let pkg = workspace.path().join("pkg");
    write_manifest(
        &pkg,
        r#"
id = "example:validator"
version = "1.0.0"

[provides."example:api"]
version = "1.0.0"
[provides."example:api".commands.run]
dependencies = []
"#,
    );
    let pkg_cfg = workspace.path().join("pkg.toml");
    fs::write(&pkg_cfg, "format_version = 1\npackages = [\"./pkg\"]\n").unwrap();

    let invalid_sidecars = [
        // Unknown capability
        r#"
format_version = 1
[capabilities."example:missing"]
version = "1.0.0"
[capabilities."example:missing".commands.run]
input = "utf8"
output = "utf8"
"#,
        // Capability version mismatch
        r#"
format_version = 1
[capabilities."example:api"]
version = "2.0.0"
[capabilities."example:api".commands.run]
input = "utf8"
output = "utf8"
"#,
        // Unknown method
        r#"
format_version = 1
[capabilities."example:api"]
version = "1.0.0"
[capabilities."example:api".commands.nope]
input = "utf8"
output = "utf8"
"#,
        // Params on non-json input
        r#"
format_version = 1
[capabilities."example:api"]
version = "1.0.0"
[capabilities."example:api".commands.run]
input = "utf8"
output = "utf8"
[[capabilities."example:api".commands.run.params]]
name = "x"
kind = "string"
"#,
        // Duplicate parameter name
        r#"
format_version = 1
[capabilities."example:api"]
version = "1.0.0"
[capabilities."example:api".commands.run]
input = "json"
output = "utf8"
[[capabilities."example:api".commands.run.params]]
name = "x"
kind = "string"
[[capabilities."example:api".commands.run.params]]
name = "x"
kind = "integer"
"#,
        // Default on required = true
        r#"
format_version = 1
[capabilities."example:api"]
version = "1.0.0"
[capabilities."example:api".commands.run]
input = "json"
output = "utf8"
[[capabilities."example:api".commands.run.params]]
name = "x"
kind = "string"
required = true
default = "bad"
"#,
        // Wrong default type (string default for integer param)
        r#"
format_version = 1
[capabilities."example:api"]
version = "1.0.0"
[capabilities."example:api".commands.run]
input = "json"
output = "utf8"
[[capabilities."example:api".commands.run.params]]
name = "port"
kind = "integer"
default = "8080"
"#,
    ];

    for (idx, sidecar) in invalid_sidecars.iter().enumerate() {
        fs::write(pkg.join("commands.toml"), sidecar).unwrap();
        let res = output(
            cli(workspace.path())
                .args(["tools", "--tool-config"])
                .arg(&pkg_cfg)
                .arg("--json"),
        );
        assert_eq!(
            res.status.code(),
            Some(1),
            "case {idx} should have failed:\n{sidecar}"
        );
        assert!(res.stdout.is_empty(), "case {idx} leaked stdout");
    }
}
