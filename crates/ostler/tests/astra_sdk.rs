//! Cross-crate Guest build, section retention and actual Engine preparation.
//! Child builds inherit the memory and concurrency limits of scripts/cargo-safe.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

use ostler::Engine;
use ostler_build::{BuildOptions, componentize};
use ostler_contract::{
    CapabilityId, ContractLimits, PluginDescriptor, Requirement, decode, matches,
};
use wasmparser::{Parser, Payload};

#[path = "astra_sdk/build.rs"]
mod build;
use build::{TARGET, build_guests, cargo, fixture, guest};

// Count actual sections independently of the production extractor.
fn descriptor(binary: &[u8], name: &str) -> PluginDescriptor {
    let mut depth = 0;
    let mut sections = Vec::new();
    for payload in Parser::new(0).parse_all(binary) {
        match payload.unwrap() {
            Payload::Version { .. } => depth += 1,
            Payload::End(_) => depth -= 1,
            Payload::CustomSection(s) if depth == 1 && s.name() == name => sections.push(s.data()),
            _ => {}
        }
    }
    assert_eq!(sections.len(), 1, "{name}");
    decode(sections[0], &ContractLimits::default()).unwrap()
}

fn prepare(engine: &Engine, name: &str) -> PluginDescriptor {
    let core = guest(name);
    let original = descriptor(&core, "ostler.contract.build");
    let bytes = componentize(&core, &BuildOptions::default()).unwrap();
    wasmparser::Validator::new().validate_all(&bytes).unwrap();
    let final_descriptor = descriptor(&bytes, "ostler.contract");
    assert_eq!(final_descriptor, original);
    assert!(final_descriptor.metadata().is_none());
    let info = engine.inspect(&bytes).unwrap();
    assert_eq!(info.descriptor(), &original);
    let start = Instant::now();
    let component = engine.compile(&bytes).unwrap();
    eprintln!(
        "{name}: core={} component={} compile={:?}",
        core.len(),
        bytes.len(),
        start.elapsed()
    );
    assert_eq!(component.info(), &info);
    original
}

// KA-T38/40, SD-T02/05/06/07/10–13/17/34/36/43, SD-T60/61 static stages
#[test]
fn independent_guest_crates_retain_full_identities_and_alias_permissions() {
    let tree = Command::new(env!("CARGO"))
        .current_dir(fixture())
        .args([
            "tree",
            "--locked",
            "--target",
            TARGET,
            "--workspace",
            "--prefix",
            "none",
        ])
        .output()
        .unwrap();
    assert!(
        tree.status.success(),
        "{}",
        String::from_utf8_lossy(&tree.stderr)
    );
    for dependency in String::from_utf8(tree.stdout).unwrap().lines() {
        assert!(
            !dependency.starts_with("ostler v") && !dependency.starts_with("wasmtime"),
            "{dependency}"
        );
    }
    build_guests();
    let engine = Engine::new().unwrap();
    let provider = prepare(&engine, "provider");
    let consumer = prepare(&engine, "consumer");
    let exports = provider.contract();
    assert_eq!(exports.exports().len(), 2);
    assert_eq!(exports.imports().len(), 0);
    for (version, expected) in [
        ("1.0.0+one", vec!["read-key", "write"]),
        ("1.0.0+two", vec!["read-key"]),
    ] {
        let id = CapabilityId::new(&ContractLimits::default(), "store", version).unwrap();
        assert_eq!(
            exports.export(&id).unwrap().iter().collect::<Vec<_>>(),
            expected
        );
    }
    let imports = consumer.contract();
    assert_eq!(imports.imports().len(), 3);
    for (alias, requirement, expected) in [
        ("ro", Requirement::Required, vec!["read-key"]),
        ("rw", Requirement::Required, vec!["read-key", "write"]),
        ("opt", Requirement::Optional, vec![]),
    ] {
        let import = imports.import(alias).unwrap();
        assert_eq!(import.capability().to_string(), "store@1.0.0+one");
        assert_eq!(import.requirement(), requirement);
        assert_eq!(import.methods().iter().collect::<Vec<_>>(), expected);
        matches(import, exports).unwrap();
    }
}

fn copy_fixture(name: &str) -> PathBuf {
    let copy = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    for package in ["api", "provider", "consumer"] {
        fs::create_dir_all(copy.join(package).join("src")).unwrap();
        for file in ["Cargo.toml", "src/lib.rs"] {
            fs::copy(
                fixture().join(package).join(file),
                copy.join(package).join(file),
            )
            .unwrap();
        }
    }
    fs::copy(fixture().join("Cargo.lock"), copy.join("Cargo.lock")).unwrap();
    let sdk = fixture()
        .join("../../../ostler-sdk")
        .canonicalize()
        .unwrap();
    let manifest = fs::read_to_string(fixture().join("Cargo.toml"))
        .unwrap()
        .replace(
            "../../../ostler-sdk",
            &sdk.to_string_lossy().replace('\\', "/"),
        );
    fs::write(copy.join("Cargo.toml"), manifest).unwrap();
    copy
}

#[test]
fn raw_identifier_cannot_shadow_binding_query_even_with_wire_override() {
    let copy = copy_fixture("astra-reserved-name");
    let source = copy.join("api/src/lib.rs");
    let original = fs::read_to_string(&source).unwrap();
    let valid = original.replace("fn exercise(", "#[wire(\"check\")] fn check(");
    assert_ne!(valid, original);
    fs::write(&source, &valid).unwrap();
    let mut check = cargo("check");
    check
        .current_dir(&copy)
        .args(["-p", "api", "--color", "never"]);
    assert!(check.status().unwrap().success());
    fs::write(source, valid.replace("fn check(", "fn r#is_bound(")).unwrap();
    let rejected = check.output().unwrap();
    assert!(!rejected.status.success());
    let diagnostics = String::from_utf8_lossy(&rejected.stderr);
    assert!(
        diagnostics.contains("is_bound is reserved for binding queries")
            && diagnostics.contains("fn r#is_bound("),
        "{diagnostics}"
    );
}

// SD-T12/60. A typo or missing dependency is not evidence of access control.
// First check the complete copied consumer, then change only its typed receiver.
#[test]
fn typed_read_only_client_cannot_write() {
    let copy = copy_fixture("astra-read-only");
    let mut check = cargo("check");
    check
        .current_dir(&copy)
        .args(["-p", "astra-consumer", "--color", "never"]);
    assert!(check.status().unwrap().success());
    let source = copy.join("consumer/src/lib.rs");
    let valid = fs::read_to_string(&source).unwrap();
    let forbidden = valid.replace("RW.write(value)", "RO.write(value)");
    assert_ne!(forbidden, valid);
    fs::write(source, forbidden).unwrap();
    let rejected = check.output().unwrap();
    assert!(!rejected.status.success(), "RO.write compiled");
    let diagnostics = String::from_utf8_lossy(&rejected.stderr);
    assert!(
        diagnostics.contains("E0599") && diagnostics.contains("RO.write(value)"),
        "{diagnostics}"
    );
}
