mod support;

use std::{ffi::OsStr, fs, path::PathBuf, process::Command};

use support::{component, provider_manifest};

#[test]
fn cli_prints_record_output_and_rejects_unknown_capability() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("cli-record");
    fs::create_dir_all(&dir).unwrap();
    let manifest = dir.join("plugin.toml");
    let wasm = dir.join("plugin.component.wasm");
    fs::write(
        &manifest,
        toml::to_string(&provider_manifest("cli")).expect("serialize manifest"),
    )
    .unwrap();
    fs::write(&wasm, component("")).unwrap();
    let bin = env!("CARGO_BIN_EXE_kernel");
    let ok = Command::new(bin)
        .args([
            manifest.as_os_str(),
            wasm.as_os_str(),
            OsStr::new("echo"),
            OsStr::new("record"),
            OsStr::new("hello"),
        ])
        .output()
        .unwrap();
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    assert_eq!(ok.stdout, b"provider:1:hello");
    let bad = Command::new(bin)
        .args([
            manifest.as_os_str(),
            wasm.as_os_str(),
            OsStr::new("missing"),
            OsStr::new("record"),
            OsStr::new("hello"),
        ])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(bad.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&bad.stderr);
    assert!(stderr.contains("missing"), "{stderr}");
}
