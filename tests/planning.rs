mod support;

use kernel::{BindingTarget, Error, InstanceSpec, Kernel, Limits, Manifest};
use support::*;

#[test]
fn batch_ids_follow_input_order_and_cycle_is_rejected_before_execution() {
    let mut k = Kernel::new(Limits::default()).unwrap();
    let provider = k
        .install(provider_manifest("provider"), &component(""))
        .unwrap();
    let consumer = k
        .install(consumer_manifest("consumer", false), &component("forward"))
        .unwrap();
    let ids = activate(
        &mut k,
        vec![
            InstanceSpec::new("consumer", consumer)
                .bind("dep", BindingTarget::Batch("provider".into())),
            InstanceSpec::new("provider", provider),
        ],
    )
    .unwrap();
    assert_eq!(k.snapshot(ids[0]).unwrap().name, "consumer");
    assert_eq!(k.snapshot(ids[1]).unwrap().name, "provider");
    assert_eq!(
        call(&mut k, ids[0], "record", b"via").unwrap(),
        b"provider:1:via"
    );
    assert_eq!(call(&mut k, ids[1], "log", b"").unwrap(), b"via\n");
    let before = k.instances().len();
    let xart = k
        .install(consumer_manifest("xart", false), &component(""))
        .unwrap();
    let yart = k
        .install(consumer_manifest("yart", false), &component(""))
        .unwrap();
    let x = InstanceSpec::new("x", xart).bind("dep", BindingTarget::Batch("y".into()));
    let y = InstanceSpec::new("y", yart).bind("dep", BindingTarget::Batch("x".into()));
    assert!(matches!(activate(&mut k, vec![x, y]), Err(Error::Cycle(_))));
    assert_eq!(k.instances().len(), before);
    assert!(
        k.instances()
            .iter()
            .all(|item| item.name != "x" && item.name != "y")
    );
}

#[test]
fn bound_optional_dependency_still_participates_in_cycle_detection() {
    let mut k = Kernel::new(Limits::default()).unwrap();
    let xart = k
        .install(consumer_manifest("x", true), &component(""))
        .unwrap();
    let yart = k
        .install(consumer_manifest("y", true), &component(""))
        .unwrap();
    let x = InstanceSpec::new("x", xart).bind("dep", BindingTarget::Batch("y".into()));
    let y = InstanceSpec::new("y", yart).bind("dep", BindingTarget::Batch("x".into()));
    assert!(matches!(activate(&mut k, vec![x, y]), Err(Error::Cycle(_))));
    assert!(k.instances().is_empty());
}

#[test]
fn missing_optional_incompatible_and_undeclared_bindings_are_distinct() {
    let mut k = Kernel::new(Limits::default()).unwrap();
    let required = k
        .install(consumer_manifest("c", false), &component(""))
        .unwrap();
    assert!(matches!(
        activate(&mut k, vec![spec("c", required)]),
        Err(Error::MissingDependency { .. })
    ));
    let optional = k
        .install(consumer_manifest("o", true), &component(""))
        .unwrap();
    assert!(activate(&mut k, vec![spec("o", optional)]).is_ok());
    let provider = k.install(provider_manifest("p"), &component("")).unwrap();
    let mut mismatched = consumer_manifest("bad", false);
    mismatched.dependencies.get_mut("dep").unwrap().version = semver::Version::new(2, 0, 0);
    let bad = k.install(mismatched, &component("")).unwrap();
    assert_eq!(
        activate(
            &mut k,
            vec![
                spec("p", provider),
                InstanceSpec::new("bad", bad).bind("dep", BindingTarget::Batch("p".into())),
            ],
        ),
        Err(Error::Incompatible("echo".into()))
    );
    let extra = k.install(provider_manifest("e"), &component("")).unwrap();
    assert_eq!(
        activate(
            &mut k,
            vec![InstanceSpec::new("e", extra).bind("nope", BindingTarget::Batch("p".into()))]
        )
        .unwrap_err(),
        Error::NotBound("nope".into())
    );
}

#[test]
fn manifest_rejects_duplicates_invalid_semver_and_unknown_fields() {
    let duplicate_capability = r#"
id = "p"
version = "1.0.0"

[provides.echo]
version = "1.0.0"

[provides.echo]
version = "2.0.0"
"#;
    let duplicate_capability = Manifest::parse(duplicate_capability).unwrap_err();
    assert!(
        matches!(duplicate_capability, Error::InvalidManifest(ref text) if text.contains("duplicate")),
        "{duplicate_capability}"
    );
    let duplicate_alias = r#"
id = "c"
version = "1.0.0"

[dependencies.dep]
id = "echo"
version = "1.0.0"

[dependencies.dep]
id = "other"
version = "1.0.0"
"#;
    let duplicate_alias = Manifest::parse(duplicate_alias).unwrap_err();
    assert!(
        matches!(duplicate_alias, Error::InvalidManifest(ref text) if text.contains("duplicate")),
        "{duplicate_alias}"
    );
    let invalid_version = r#"
id = "p"
version = "not-a-version"
"#;
    assert!(matches!(
        Manifest::parse(invalid_version),
        Err(Error::InvalidManifest(_))
    ));
    let unknown = r#"
id = "p"
version = "1.0.0"
extra = 1
"#;
    let unknown = Manifest::parse(unknown).unwrap_err();
    assert!(
        matches!(unknown, Error::InvalidManifest(ref text) if text.contains("unknown field")),
        "{unknown}"
    );
    let too_long = format!("id = \"{}\"\nversion = \"1.0.0\"\n", "n".repeat(129));
    assert!(matches!(
        Manifest::parse(&too_long),
        Err(Error::InvalidManifest(_))
    ));
    assert!(matches!(
        Kernel::new(Limits::default()).unwrap().activate(vec![]),
        Err(Error::InvalidManifest(_))
    ));
}

#[test]
fn reentrant_configuration_is_rejected_as_a_cycle_before_execution() {
    let mut k = Kernel::new(Limits::default()).unwrap();
    let a = k
        .install(consumer_manifest("a", false), &component(""))
        .unwrap();
    let b = k
        .install(consumer_manifest("b", false), &component(""))
        .unwrap();
    let x = InstanceSpec::new("a", a).bind("dep", BindingTarget::Batch("b".into()));
    let y = InstanceSpec::new("b", b).bind("dep", BindingTarget::Batch("a".into()));
    assert!(matches!(activate(&mut k, vec![x, y]), Err(Error::Cycle(_))));
    assert!(k.instances().is_empty());
}
