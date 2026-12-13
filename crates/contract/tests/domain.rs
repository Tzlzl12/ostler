use std::collections::{BTreeSet, HashSet};

use ostler_contract::{
    CapabilityId, ContractLimits, ExportDecl, ImportDecl, PluginContract, PluginDescriptor,
    PluginMetadata, Requirement, matches,
};

fn export(version: &str, methods: &[&str]) -> ExportDecl {
    ExportDecl {
        name: "storage".into(),
        version: version.into(),
        methods: methods.iter().map(|m| m.to_string()).collect(),
    }
}

fn import(alias: &str, methods: &[&str], requirement: Requirement) -> ImportDecl {
    let ExportDecl {
        name,
        version,
        methods,
    } = export("1.0.0+one", methods);
    ImportDecl {
        alias: alias.into(),
        name,
        version,
        methods,
        requirement,
    }
}

// KA-T03/04/23
#[test]
fn identifiers_use_one_case_sensitive_ascii_grammar() {
    let limits = ContractLimits::default();
    for (id, ok) in [
        ("0", true),
        ("a", true),
        ("X._-0", true),
        ("", false),
        (" ", false),
        ("a ", false),
        (" a", false),
        ("_x", false),
        (".x", false),
        ("-x", false),
        ("a\n", false),
        ("x@y", false),
        ("x/y", false),
        ("雪", false),
        ("x\0", false),
    ] {
        assert_eq!(
            CapabilityId::new(&limits, id, "1.0.0").is_ok(),
            ok,
            "name {id:?}"
        );
        let alias = import(id, &[], Requirement::Required);
        assert_eq!(
            PluginContract::new(&limits, [], [alias]).is_ok(),
            ok,
            "alias {id:?}"
        );
        let method = export("1.0.0", &[id]);
        assert_eq!(
            PluginContract::new(&limits, [method], []).is_ok(),
            ok,
            "method {id:?}"
        );
    }
    let allowed = ContractLimits {
        max_identifier_bytes: 140,
        ..limits
    };
    let long = "A".repeat(140);
    assert!(CapabilityId::new(&allowed, &long, "1.0.0").is_ok());
    assert!(CapabilityId::new(&allowed, &format!("{long}A"), "1.0.0").is_err());
    for short in [
        ContractLimits {
            max_identifier_bytes: 0,
            ..limits
        },
        ContractLimits {
            max_contract_bytes: 0,
            ..limits
        },
    ] {
        assert!(short.validate().is_err());
    }
}

// KA-T05/06
#[test]
fn identity_preserves_pre_release_and_build_metadata() {
    let limits = ContractLimits::default();
    let versions = [
        "1.0.0",
        "1.0.0+one",
        "1.0.0+One",
        "1.0.0+two",
        "1.0.0-rc.1+One.00",
        "18446744073709551615.0.0",
    ];
    let mut ordered = BTreeSet::new();
    let mut hashed = HashSet::new();
    for version in versions {
        let cap = CapabilityId::new(&limits, "X", version).unwrap();
        assert_eq!(cap.name(), "X");
        assert_eq!(cap.version().to_string(), version);
        assert_eq!(cap.to_string(), format!("X@{version}"));
        assert!(ordered.insert(cap.clone()));
        assert!(hashed.insert(cap));
        assert!(hashed.contains(&CapabilityId::new(&limits, "X", version).unwrap()));
    }
    for bad in [
        "",
        " 1.0.0",
        "v1.0.0",
        "1.0.0 ",
        "1",
        "1.2",
        "1.*",
        "^1.0.0",
        ">=1.0.0",
        "01.0.0",
        "1.0.0-01",
        "1.0.0+",
        "1.0.0-",
        "18446744073709551616.0.0",
    ] {
        assert!(CapabilityId::new(&limits, "X", bad).is_err(), "{bad:?}");
        assert!(PluginMetadata::new(&limits, "X", bad).is_err(), "{bad:?}");
    }
}

// KA-T02/11/12/13. Exercise the static authority only. Execution must
// independently enforce each alias against its actual bound instance.
#[test]
fn exact_match_includes_empty_imports_and_never_unions_alias_permissions() {
    let limits = ContractLimits::default();
    let consumer = PluginContract::new(
        &limits,
        [],
        [
            import("db", &["read"], Requirement::Required),
            import("DB", &["read", "write"], Requirement::Optional),
            import("empty", &[], Requirement::Required),
        ],
    )
    .unwrap();
    let ro = consumer.import("db").unwrap();
    let rw = consumer.import("DB").unwrap();
    let empty = consumer.import("empty").unwrap();
    assert_eq!(rw.capability(), ro.capability());
    assert_eq!(rw.requirement(), Requirement::Optional);
    assert!(ro.allows("read"));
    assert!(!ro.allows("Read"));
    assert!(!ro.allows("write"));
    assert!(rw.allows("write"));
    assert!(empty.methods().is_empty());
    assert!(!empty.allows("read"));
    assert!(consumer.import("Db").is_none());
    let wrong_version = export("1.0.0+two", &["read", "write"]);
    let wrong = PluginContract::new(&limits, [wrong_version], []).unwrap();
    for import in [ro, rw, empty] {
        assert!(matches(import, &wrong).is_err());
    }
    let split = PluginContract::new(
        &limits,
        [
            export("1.0.0+one", &["read"]),
            export("1.0.0+two", &["read", "write"]),
        ],
        [],
    )
    .unwrap();
    assert!(matches(ro, &split).is_ok());
    assert!(matches(empty, &split).is_ok());
    assert!(matches(rw, &split).is_err());
    let provider = PluginContract::new(
        &limits,
        [export("1.0.0+one", &["read", "write", "extra"])],
        [],
    )
    .unwrap();
    let metadata = PluginMetadata::new(&limits, " 雪 plugin ", "5.6.7").unwrap();
    assert_eq!(metadata.name(), " 雪 plugin ");
    for meta in [None, Some(metadata)] {
        let desc = PluginDescriptor::new(&limits, provider.clone(), meta).unwrap();
        assert!(matches(rw, desc.contract()).is_ok());
        assert!(matches(ro, desc.contract()).is_ok());
    }
}

// KA-T08/09/22/23/24/36
#[test]
fn constructors_reject_duplicates_and_stop_at_first_excess_item() {
    let limits = ContractLimits {
        max_exports: 1,
        ..ContractLimits::default()
    };
    let input = (0..).map(|i| {
        assert!(i < 2, "read past the first disallowed export");
        export(&format!("1.0.{i}"), &[])
    });
    assert!(PluginContract::new(&limits, input, []).is_err());
    let limits = ContractLimits::default();
    for name in ["", "  ", "\u{2003}", "x\t", "a\u{7f}"] {
        assert!(PluginMetadata::new(&limits, name, "1.2.3").is_err());
    }
    assert!(PluginContract::new(&limits, [export("1.0.0", &["a", "a"])], []).is_err());
    assert!(
        PluginContract::new(&limits, [export("1.0.0", &[]), export("1.0.0", &[])], []).is_err()
    );
    assert!(
        PluginContract::new(
            &limits,
            [],
            [
                import("d", &[], Requirement::Optional),
                import("d", &[], Requirement::Required)
            ]
        )
        .is_err()
    );
    let contract = PluginContract::new(&limits, [export("1.0.0", &["read"])], []).unwrap();
    let tiny_json = ContractLimits {
        max_contract_bytes: 1,
        ..limits
    };
    let desc = PluginDescriptor::new(&tiny_json, contract, None).unwrap();
    assert!(desc.validate(&tiny_json).is_ok());
    let strict = ContractLimits {
        max_identifier_bytes: 6,
        ..limits
    };
    assert!(desc.validate(&strict).is_err());
    assert!(PluginDescriptor::new(&strict, desc.contract().clone(), None).is_err());
}
