use semver::Version;

use super::{CapabilityDecl, Manifest};
use crate::Error;

fn parse(text: &str) -> Manifest {
    Manifest::parse(text).unwrap_or_else(|error| panic!("parse failed: {error}"))
}

fn version(text: &str) -> Version {
    Version::parse(text).unwrap()
}

fn capability(name: &str, ver: &str) -> CapabilityDecl {
    CapabilityDecl {
        name: name.into(),
        version: version(ver),
    }
}

const SAMPLE: &str = r#"
id = "billing"
version = "1.2.3"

[provides.charge]
version = "1.0.0"

[provides.charge.commands.run]
dependencies = ["ledger", "tax"]

[provides.charge.commands.audit]
dependencies = ["ledger"]

[provides.refund]
version = "3.1.0"

[provides.refund.commands.run]
dependencies = ["ledger"]

[dependencies.ledger]
id = "ledger"
version = "2.0.0"

[dependencies.tax]
id = "tax"
version = "1.4.0"
optional = true
"#;

#[test]
fn parses_and_roundtrips_commands_and_dependencies() {
    let manifest = parse(SAMPLE);
    assert_eq!(manifest.id, "billing");
    assert_eq!(manifest.version, version("1.2.3"));
    assert_eq!(manifest.provides["charge"].version, version("1.0.0"));
    assert_eq!(
        manifest.provides["charge"].commands["run"].dependencies,
        ["ledger", "tax"]
    );
    assert_eq!(
        manifest.provides["charge"].commands["audit"].dependencies,
        ["ledger"]
    );
    assert_eq!(
        manifest.provides["refund"].commands["run"].dependencies,
        ["ledger"]
    );
    assert!(!manifest.dependencies["ledger"].optional);
    assert!(manifest.dependencies["tax"].optional);
    assert_eq!(
        manifest.dependencies["ledger"].capability(),
        capability("ledger", "2.0.0")
    );

    let encoded = toml::to_string(&manifest).expect("serialize");
    assert_eq!(Manifest::parse(&encoded).unwrap(), manifest);
}

#[test]
fn same_method_name_is_scoped_to_its_capability() {
    let manifest = parse(SAMPLE);
    assert_eq!(
        manifest.command("charge", "run").unwrap().dependencies,
        ["ledger", "tax"]
    );
    assert_eq!(
        manifest.command("refund", "run").unwrap().dependencies,
        ["ledger"]
    );
    assert!(matches!(
        manifest.command("charge", "missing"),
        Err(Error::UnknownCommand { capability, method })
            if capability == "charge" && method == "missing"
    ));
    assert!(matches!(
        manifest.command("absent", "run"),
        Err(Error::NotBound(name)) if name == "absent"
    ));
}

#[test]
fn empty_command_table_does_not_admit_undeclared_methods() {
    let manifest = parse(
        r#"
id = "p"
version = "1.0.0"

[provides.echo]
version = "1.0.0"
"#,
    );
    assert!(manifest.provides["echo"].commands.is_empty());
    assert!(matches!(
        manifest.command("echo", "run"),
        Err(Error::UnknownCommand { .. })
    ));
}

#[test]
fn versions_match_exactly_and_independently() {
    let manifest = parse(
        r#"
id = "p"
version = "9.0.0"

[provides.echo]
version = "1.0.0"

[dependencies.same]
id = "echo"
version = "1.0.0"

[dependencies.next]
id = "echo"
version = "2.0.0"
"#,
    );
    assert!(manifest.provides_capability(&capability("echo", "1.0.0")));
    assert!(!manifest.provides_capability(&capability("echo", "2.0.0")));
    assert!(!manifest.provides_capability(&capability("other", "1.0.0")));
    assert_eq!(
        manifest.dependencies["same"].capability(),
        capability("echo", "1.0.0")
    );
    assert_eq!(
        manifest.dependencies["next"].capability(),
        capability("echo", "2.0.0")
    );
    assert_ne!(manifest.version, manifest.provides["echo"].version);
}

#[test]
fn rejects_illegal_dangling_and_duplicate_references() {
    let illegal = [
        "id = \"\"\nversion = \"1.0.0\"\n",
        "id = \"bad name\"\nversion = \"1.0.0\"\n",
        "id = \"p\"\nversion = \"1.0.0\"\n\n[provides.\"\"]\nversion = \"1.0.0\"\n",
        "id = \"p\"\nversion = \"1.0.0\"\n\n[provides.echo]\nversion = \"1.0.0\"\n\n[provides.echo.commands.\"bad name\"]\n",
        "id = \"p\"\nversion = \"1.0.0\"\n\n[dependencies.dep]\nid = \"bad name\"\nversion = \"1.0.0\"\n",
        "id = \"p\"\nversion = \"1.0.0\"\n\n[dependencies.\"bad name\"]\nid = \"echo\"\nversion = \"1.0.0\"\n",
        &format!("id = \"{}\"\nversion = \"1.0.0\"\n", "n".repeat(129)),
    ];
    for text in illegal {
        assert!(
            matches!(Manifest::parse(text), Err(Error::InvalidManifest(_))),
            "{text}"
        );
    }

    let dangling = Manifest::parse(
        r#"
id = "p"
version = "1.0.0"

[provides.echo]
version = "1.0.0"

[provides.echo.commands.run]
dependencies = ["missing"]

[dependencies.dep]
id = "other"
version = "1.0.0"
"#,
    );
    assert!(matches!(
        dangling,
        Err(Error::InvalidManifest(message)) if message.contains("dangling")
    ));

    let duplicate = Manifest::parse(
        r#"
id = "p"
version = "1.0.0"

[provides.echo]
version = "1.0.0"

[provides.echo.commands.run]
dependencies = ["dep", "dep"]

[dependencies.dep]
id = "other"
version = "1.0.0"
"#,
    );
    assert!(matches!(
        duplicate,
        Err(Error::InvalidManifest(message)) if message.contains("duplicate command dependency")
    ));
}

#[test]
fn rejects_unknown_and_legacy_fields() {
    let rejected = [
        r#"
id = "p"
version = "1.0.0"
extra = 1
"#,
        r#"
id = "p"
version = "1.0.0"
requires = []
"#,
        r#"
id = "p"
version = "1.0.0"

[[provides]]
name = "echo"
version = "1.0.0"
"#,
        r#"
id = "p"
version = "1.0.0"

[provides.echo]
version = "1.0.0"
name = "echo"
"#,
        r#"
id = "p"
version = "1.0.0"

[dependencies.dep]
id = "echo"
version = "1.0.0"
alias = "dep"
"#,
        r#"
id = "p"
version = "1.0.0"

[dependencies.dep]
id = "echo"
version = "1.0.0"

[dependencies.dep.capability]
name = "echo"
version = "1.0.0"
"#,
        r#"
id = "p"
version = "1.0.0"

[provides.echo]
version = "1.0.0"

[provides.echo.commands.run]
dependencies = ["dep"]
fallback = true

[dependencies.dep]
id = "echo"
version = "1.0.0"
"#,
    ];
    for text in rejected {
        assert!(Manifest::parse(text).is_err(), "{text}");
    }
}
