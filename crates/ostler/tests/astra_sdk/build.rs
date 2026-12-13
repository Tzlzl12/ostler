//! Build helpers shared by the integration suite and the private prelink test.
//! Cargo inherits the enclosing cargo-safe cgroup and job count.
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
pub(crate) const TARGET: &str = "wasm32-unknown-unknown";

pub(crate) fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/astra_sdk")
}

fn output() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/astra-guest")
}

pub(crate) fn cargo(action: &str) -> Command {
    let mut command = Command::new(env!("CARGO"));
    command
        .current_dir(fixture())
        .args([action, "--locked", "--release", "--target", TARGET])
        .arg("--target-dir")
        .arg(output());
    command
}

pub(crate) fn guest(name: &str) -> Vec<u8> {
    fs::read(
        output()
            .join(TARGET)
            .join("release")
            .join(format!("astra_{name}.wasm")),
    )
    .unwrap()
}

pub(crate) fn build_guests() {
    assert!(
        cargo("build")
            .arg("--workspace")
            .status()
            .unwrap()
            .success()
    );
}
