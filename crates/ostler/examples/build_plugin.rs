//! Build and publish one SDK plugin from a Cargo project.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use ostler::PluginPackager;
use serde::Deserialize;

const USAGE: &str = "usage: build_plugin <Cargo.toml> <package-name> <new-package-directory>";

#[derive(Deserialize)]
struct CargoMetadata {
    packages: Vec<CargoPackage>,
}

#[derive(Deserialize)]
struct CargoPackage {
    name: String,
    id: String,
}

#[derive(Deserialize)]
#[serde(tag = "reason", rename_all = "kebab-case")]
enum CargoMessage {
    CompilerArtifact {
        package_id: String,
        target: CargoTarget,
        filenames: Vec<PathBuf>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct CargoTarget {
    kind: Vec<String>,
    crate_types: Vec<String>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let manifest = PathBuf::from(args.next().ok_or(USAGE)?);
    let package = args.next().ok_or(USAGE)?;
    let package = package.to_str().ok_or("package name must be UTF-8")?;
    let directory = PathBuf::from(args.next().ok_or(USAGE)?);
    if args.next().is_some() {
        return Err(USAGE.into());
    }

    let core = build_core(&manifest, package)?;
    let published = PluginPackager::default().package(core, directory)?;
    println!("{:?}", published.directory());
    Ok(())
}

fn build_core(manifest: &Path, package: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let manifest = manifest.canonicalize()?;
    let project = manifest.parent().ok_or("expected a Cargo manifest path")?;
    let executable = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let cargo = || {
        let mut command = Command::new(&executable);
        command.current_dir(project).stderr(Stdio::inherit());
        command
    };

    let metadata = cargo()
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--manifest-path",
        ])
        .arg(&manifest)
        .output()?;
    if !metadata.status.success() {
        return Err(format!("cargo metadata failed with {}", metadata.status).into());
    }
    let metadata: CargoMetadata = serde_json::from_slice(&metadata.stdout)?;
    let selected = metadata
        .packages
        .iter()
        .find(|candidate| candidate.name == package)
        .ok_or_else(|| format!("no workspace package named {package:?}"))?;

    let build = cargo()
        .args([
            "build",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
            "--lib",
            "--message-format=json-render-diagnostics",
            "--manifest-path",
        ])
        .arg(&manifest)
        .arg("--package")
        .arg(&selected.id)
        .output()?;
    if !build.status.success() {
        return Err(format!("cargo build for {package:?} failed with {}", build.status).into());
    }
    core_artifact(&build.stdout, &selected.id)
}

fn core_artifact(messages: &[u8], package_id: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let mut core = None;
    for line in messages
        .split(|byte| *byte == b'\n')
        .filter(|line| line.starts_with(b"{"))
    {
        if let CargoMessage::CompilerArtifact {
            package_id: id,
            target,
            filenames,
        } = serde_json::from_slice(line)?
            && id == package_id
            && target.kind.iter().any(|kind| kind == "cdylib")
            && target.crate_types.iter().any(|kind| kind == "cdylib")
        {
            for path in filenames
                .into_iter()
                .filter(|path| path.extension() == Some(OsStr::new("wasm")))
            {
                if core.replace(path).is_some() {
                    return Err("cargo reported multiple Wasm cdylib artifacts".into());
                }
            }
        }
    }
    core.ok_or_else(|| "cargo reported no Wasm cdylib artifact for the selected package".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SELECTED: &[u8] = br#"{"reason":"compiler-artifact","package_id":"selected","target":{"kind":["cdylib","rlib"],"crate_types":["cdylib","rlib"]},"filenames":["custom output/renamed.wasm","custom output/librenamed.rlib"]}"#;

    #[test]
    fn uses_the_selected_packages_reported_wasm_filename() {
        let other_messages = br#"
{"reason":"compiler-artifact","package_id":"dependency","target":{"kind":["cdylib"],"crate_types":["cdylib"]},"filenames":["dependency.wasm"]}
{"reason":"compiler-artifact","package_id":"selected","target":{"kind":["custom-build"],"crate_types":["bin"]},"filenames":["build-script"]}
{"reason":"build-finished","success":true}
"#;
        let messages = [other_messages, SELECTED].concat();
        assert_eq!(
            core_artifact(&messages, "selected").unwrap(),
            PathBuf::from("custom output/renamed.wasm"),
        );
    }

    #[test]
    fn rejects_missing_and_ambiguous_wasm_artifacts() {
        assert!(core_artifact(SELECTED, "different package").is_err());
        let two_artifacts = [SELECTED, b"\n", SELECTED].concat();
        assert!(core_artifact(&two_artifacts, "selected").is_err());
    }
}
