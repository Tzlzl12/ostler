use ostler_contract::{ContractLimits, PluginDescriptor, decode, encode};

const EMPTY: &str = r#"{"schema":1,"exports":[],"imports":[]}"#;
const EXPORT: &str = r#"{"name":"X","version":"1.0.0","methods":["a","b"]}"#;
const IMPORT: &str =
    r#"{"alias":"d","name":"X","version":"1.0.0","methods":["a"],"requirement":"optional"}"#;
const META: &str = r#"{"name":"雪","version":"1.0.0"}"#;

fn document(exports: &str, imports: &str) -> String {
    format!(r#"{{"schema":1,"metadata":{META},"exports":[{exports}],"imports":[{imports}]}}"#)
}

fn read(json: &str) -> PluginDescriptor {
    decode(json.as_bytes(), &ContractLimits::default()).unwrap()
}

fn reject(json: &str) {
    assert!(
        decode(json.as_bytes(), &ContractLimits::default()).is_err(),
        "accepted {json}"
    );
}

// KA-T30/31. Preserve duplicate keys verbatim, including escaped keys.
#[test]
fn strict_object_shape_at_every_level() {
    for schema in ["null", "true", r#""1""#, "0", "2", "1.0", "1e0", "NaN"] {
        reject(&EMPTY.replace(":1", &format!(":{schema}")));
    }
    for json in [
        r#"{"exports":[],"imports":[]}"#,
        r#"{"schema":1,"imports":[]}"#,
        r#"{"schema":1,"exports":[]}"#,
        r#"{"schema":1,"exports":{},"imports":[]}"#,
        r#"{"schema":1,"exports":[],"imports":null}"#,
        r#"{"schema":1,"sch\u0065ma":1,"exports":[],"imports":[]}"#,
        r#"[1,[],[]]"#,
    ] {
        reject(json);
    }

    let full = document(EXPORT, IMPORT);
    for (object, duplicate) in [
        (full.as_str(), r#""schema":1"#),
        (META, r#""name":"雪""#),
        (EXPORT, r#""version":"1.0.0""#),
        (IMPORT, r#""ali\u0061s":"d""#),
    ] {
        for field in [duplicate, r#""unknown":true"#] {
            let edited = object.replacen('{', &format!("{{{field},"), 1);
            reject(&full.replace(object, &edited));
        }
    }
    for meta in [
        "null",
        "{}",
        r#"["雪","1.0.0"]"#,
        r#"{"name":"雪"}"#,
        r#"{"version":"1.0.0"}"#,
    ] {
        reject(&full.replace(META, meta));
    }
    for bad in [
        "null",
        r#"["X","1.0.0",["a"]]"#,
        r#"{"name":"X","version":"1.0.0"}"#,
    ] {
        reject(&document(bad, IMPORT));
    }
    for bad in ["null", r#"["d","X","1.0.0",["a"],"optional"]"#] {
        reject(&document(EXPORT, bad));
    }
    for field in [
        r#""alias":"d","#,
        r#""name":"X","#,
        r#""version":"1.0.0","#,
        r#""methods":["a"],"#,
        r#","requirement":"optional""#,
    ] {
        reject(&document(EXPORT, &IMPORT.replace(field, "")));
    }
    for req in ["null", "true", r#""Optional""#, r#""*""#] {
        reject(&full.replace(r#""optional""#, req));
    }
    for methods in ["null", r#""a""#, "[1]", "[null]"] {
        reject(&full.replace(r#"["a"]"#, methods));
    }
}

// KA-T31/32
#[test]
fn exactly_one_utf8_json_value() {
    let mut invalid = document(EXPORT, IMPORT).into_bytes();
    let pos = invalid.iter().position(|b| !b.is_ascii()).unwrap();
    invalid[pos] = 0xff;
    assert!(decode(&invalid, &ContractLimits::default()).is_err());
    for json in [
        format!("\u{feff}{EMPTY}"),
        format!("{EMPTY}{EMPTY}"),
        format!("//comment\n{EMPTY}"),
        EMPTY.replace('}', ",}"),
    ] {
        reject(&json);
    }
    let bare = read(&format!(" \n{EMPTY}\r\t"));
    assert!(bare.metadata().is_none());
    assert_eq!(
        encode(&bare, &ContractLimits::default()).unwrap(),
        EMPTY.as_bytes()
    );
}

// KA-T08/09
#[test]
fn reject_duplicates_before_map_or_set_conversion() {
    reject(&document(&format!("{EXPORT},{EXPORT}"), IMPORT));
    reject(&document(EXPORT, &format!("{IMPORT},{IMPORT}")));
    reject(&document(
        EXPORT,
        &format!("{IMPORT},{}", IMPORT.replace("optional", "required")),
    ));
    reject(&document(&EXPORT.replace(r#""b""#, r#""\u0061""#), IMPORT));
    reject(&document(
        EXPORT,
        &IMPORT.replace(r#"["a"]"#, r#"["a","a"]"#),
    ));
}

// KA-T10/32/33
#[test]
fn stable_encoding_orders_complete_identities_aliases_and_methods() {
    let first = EXPORT.replace("1.0.0", "1.0.0+one");
    let last = EXPORT.replace("1.0.0", "1.0.0+two");
    let other = IMPORT
        .replace(r#""d""#, r#""A""#)
        .replace("optional", "required");
    let sorted = document(&format!("{first},{last}"), &format!("{other},{IMPORT}"));
    let shuffled = document(&format!("{last},{first}"), &format!("{IMPORT},{other}"))
        .replace(r#"["a","b"]"#, r#"["b","\u0061"]"#)
        .replace('雪', r#"\u96ea"#);
    let desc = read(&shuffled);
    assert_eq!(desc, read(&sorted));
    assert_eq!(
        encode(&desc, &ContractLimits::default()).unwrap(),
        sorted.as_bytes()
    );
}

// KA-T33/34/35. The metadata weight includes "name" and "version".
// Value bytes count UTF-8 values only, separately for both uses of X@1.0.0.
#[test]
fn independent_inclusive_limits_apply_again_when_encoding() {
    let json = document(EXPORT, IMPORT);
    let exact = ContractLimits {
        max_contract_bytes: json.len(),
        max_imports: 1,
        max_exports: 1,
        max_methods_per_interface: 2,
        max_total_methods: 3,
        max_identifier_bytes: 5,
        max_metadata_bytes: 4 + 7 + 3 + 5,
        max_contract_value_bytes: (3 + 5) + (1 + 5 + 2) + (1 + 1 + 5 + 1 + 8),
    };
    let desc = decode(json.as_bytes(), &exact).unwrap();
    assert_eq!(encode(&desc, &exact).unwrap(), json.as_bytes());
    assert!(decode(format!("{json} ").as_bytes(), &exact).is_err());
    assert!(decode(json.replace('雪', r#"\u96ea"#).as_bytes(), &exact).is_err());
    for limits in [
        ContractLimits {
            max_contract_bytes: json.len() - 1,
            ..exact
        },
        ContractLimits {
            max_imports: 0,
            ..exact
        },
        ContractLimits {
            max_exports: 0,
            ..exact
        },
        ContractLimits {
            max_methods_per_interface: 1,
            ..exact
        },
        ContractLimits {
            max_total_methods: 2,
            ..exact
        },
        ContractLimits {
            max_identifier_bytes: 4,
            ..exact
        },
        ContractLimits {
            max_metadata_bytes: 18,
            ..exact
        },
        ContractLimits {
            max_contract_value_bytes: 31,
            ..exact
        },
    ] {
        assert!(decode(json.as_bytes(), &limits).is_err(), "{limits:?}");
        assert!(encode(&desc, &limits).is_err(), "{limits:?}");
    }
    let none = ContractLimits {
        max_imports: 0,
        max_exports: 0,
        max_total_methods: 0,
        max_methods_per_interface: 0,
        ..ContractLimits::default()
    };
    assert!(decode(EMPTY.as_bytes(), &none).is_ok());
    let empty_methods = document(&EXPORT.replace(r#"["a","b"]"#, "[]"), "");
    let no_methods = ContractLimits {
        max_exports: 1,
        ..none
    };
    assert!(decode(empty_methods.as_bytes(), &no_methods).is_ok());
    assert!(decode(document(EXPORT, "").as_bytes(), &no_methods).is_err());
}

// KA-T36
#[test]
fn large_invalid_inputs_do_not_echo_the_entire_value_in_diagnostics() {
    let long = "x".repeat(32_000);
    for json in [
        document(&EXPORT.replace('X', &long), IMPORT),
        EMPTY.replace("schema", &long),
        document(&format!("{}0{}", "[".repeat(1000), "]".repeat(1000)), ""),
        document(&vec![EXPORT; 1000].join(","), ""),
    ] {
        let err = decode(json.as_bytes(), &ContractLimits::default()).unwrap_err();
        assert!(!format!("{err:?}").contains(&long));
        assert!(!err.to_string().contains(&long));
    }
}
