mod support;

use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

use ostler::{
    AssemblyError, Error, FaultKind, InstanceId, Kernel, LimitAllowance, LimitOverrides, Limits,
    ManagementError, Phase, RuntimeConfig, Termination,
};
use support::{activate, call, component, provider_manifest, spec, stop};

fn scratch(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("configuration-tests")
        .join(name);
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).expect("create scratch directory");
    path
}

fn parse(text: &str) -> RuntimeConfig {
    RuntimeConfig::parse(text).unwrap_or_else(|error| panic!("parse failed: {error}"))
}

fn assert_not_allowed(result: Result<Limits, ManagementError>, field: &str) {
    match result {
        Err(ManagementError::LimitNotAllowed { field: got }) => assert_eq!(got, field),
        other => panic!("expected LimitNotAllowed for {field}, got {other:?}"),
    }
}

fn assert_exceeded(
    result: Result<Limits, ManagementError>, field: &str, requested: u128, maximum: u128,
    unit: &str,
) {
    match result {
        Err(ManagementError::LimitExceeded {
            field: got,
            requested: got_requested,
            maximum: got_maximum,
            unit: got_unit,
        }) => {
            assert_eq!(got, field);
            assert_eq!(got_requested, requested);
            assert_eq!(got_maximum, maximum);
            assert_eq!(got_unit, unit);
        }
        other => panic!("expected LimitExceeded for {field}, got {other:?}"),
    }
}

fn assert_invalid_limit(result: Result<impl std::fmt::Debug, ManagementError>, field: &str) {
    match result {
        Err(ManagementError::InvalidLimit { field: got }) => assert_eq!(got, field),
        other => panic!("expected InvalidLimit for {field}, got {other:?}"),
    }
}

fn kernel_from_resolved(text: &str, defaults: &Limits, allowed: &LimitAllowance) -> Kernel {
    let limits = parse(text)
        .resolve_limits_with(defaults, Some(allowed))
        .unwrap_or_else(|error| panic!("resolve failed: {error}"));
    Kernel::new(limits).unwrap_or_else(|error| panic!("kernel from resolved limits: {error}"))
}

fn install_one(kernel: &mut Kernel, name: &str) -> InstanceId {
    let artifact = kernel
        .install(provider_manifest(name), &component(""))
        .unwrap_or_else(|error| panic!("install {name}: {error}"));
    activate(kernel, vec![spec(name, artifact)])
        .unwrap_or_else(|error| panic!("activate {name}: {error}"))[0]
}

#[test]
fn resolved_open_fields_keep_closed_defaults_and_submillisecond_precision() {
    let defaults = Limits {
        max_artifacts: 7,
        max_instances: 9,
        max_history: 11,
        max_component_bytes: 13,
        max_payload_bytes: 17,
        max_method_bytes: 19,
        max_resource_handles: 23,
        memory_bytes: 29,
        fuel: 100,
        fuel_yield_interval: 10,
        max_nesting: 3,
        max_nested_calls: 5,
        queue_capacity: 2,
        call_timeout: Duration::new(1, 250_000),
    };
    let allowed = LimitAllowance {
        max_instances: Some(3),
        queue_capacity: Some(4),
        call_timeout: Some(Duration::from_millis(250)),
        max_payload_bytes: Some(128),
        memory_bytes: Some(65_536),
        max_history: Some(2),
    };
    let absent = parse("");
    let empty = parse("[limits]\n");
    assert_eq!(absent.limits, LimitOverrides::default());
    assert_eq!(empty.limits, LimitOverrides::default());
    assert_eq!(
        absent
            .resolve_limits_with(&defaults, Some(&LimitAllowance::default()))
            .unwrap(),
        defaults
    );
    assert_eq!(
        empty
            .resolve_limits_with(&defaults, Some(&LimitAllowance::default()))
            .unwrap(),
        defaults,
        "an empty table must preserve sub-millisecond timeout precision"
    );

    let resolved = parse(
        "[limits]\n\
         max_instances = 3\n\
         queue_capacity = 4\n\
         call_timeout_ms = 250\n\
         max_payload_bytes = 128\n\
         memory_bytes = 65536\n\
         max_history = 2\n",
    )
    .resolve_limits_with(&defaults, Some(&allowed))
    .unwrap();
    assert_eq!(
        resolved,
        Limits {
            max_instances: 3,
            queue_capacity: 4,
            call_timeout: Duration::from_millis(250),
            max_payload_bytes: 128,
            memory_bytes: 65_536,
            max_history: 2,
            ..defaults
        }
    );
}

#[test]
fn zero_history_and_timeout_are_legal_but_omission_keeps_defaults() {
    let defaults = Limits {
        max_history: 11,
        call_timeout: Duration::new(1, 250_000),
        max_instances: 9,
        ..Limits::default()
    };
    let allowed = LimitAllowance {
        max_history: Some(0),
        call_timeout: Some(Duration::ZERO),
        max_instances: Some(9),
        ..LimitAllowance::default()
    };
    let omitted = parse("[limits]\nmax_instances = 9\n")
        .resolve_limits_with(&defaults, Some(&allowed))
        .unwrap();
    assert_eq!(omitted.max_history, 11);
    assert_eq!(omitted.call_timeout, Duration::new(1, 250_000));
    assert_eq!(omitted.max_instances, 9);

    let explicit = parse(
        "[limits]\n\
         max_history = 0\n\
         call_timeout_ms = 0\n\
         max_instances = 9\n",
    );
    assert_eq!(explicit.limits.max_history, Some(0));
    assert_eq!(explicit.limits.call_timeout_ms, Some(0));
    let resolved = explicit
        .resolve_limits_with(&defaults, Some(&allowed))
        .unwrap();
    assert_eq!(resolved.max_history, 0);
    assert_eq!(resolved.call_timeout, Duration::ZERO);
    assert_eq!(resolved.max_instances, defaults.max_instances);
    assert_eq!(resolved.fuel, defaults.fuel);

    assert_not_allowed(
        parse("[limits]\nmax_history = 0\n")
            .resolve_limits_with(&defaults, Some(&LimitAllowance::default())),
        "max_history",
    );
    assert_not_allowed(
        parse("[limits]\ncall_timeout_ms = 0\n")
            .resolve_limits_with(&defaults, Some(&LimitAllowance::default())),
        "call_timeout_ms",
    );
}

#[test]
fn unpermitted_explicit_requests_are_rejected_even_at_the_default() {
    let defaults = Limits {
        call_timeout: Duration::from_millis(1_500),
        ..Limits::default()
    };
    let requests = [
        (
            format!("max_instances = {}", defaults.max_instances),
            "max_instances",
        ),
        (
            format!("queue_capacity = {}", defaults.queue_capacity),
            "queue_capacity",
        ),
        (
            format!("max_payload_bytes = {}", defaults.max_payload_bytes),
            "max_payload_bytes",
        ),
        (
            format!("memory_bytes = {}", defaults.memory_bytes),
            "memory_bytes",
        ),
        (
            format!("max_history = {}", defaults.max_history),
            "max_history",
        ),
        (
            format!("call_timeout_ms = {}", defaults.call_timeout.as_millis()),
            "call_timeout_ms",
        ),
    ];
    for (body, field) in requests {
        let config = parse(&format!("[limits]\n{body}\n"));
        assert_not_allowed(
            config.resolve_limits_with(&defaults, Some(&LimitAllowance::default())),
            field,
        );
    }

    let sub_ms = Limits {
        call_timeout: Duration::from_millis(1_500) + Duration::from_nanos(250),
        ..defaults
    };
    assert_not_allowed(
        parse("[limits]\ncall_timeout_ms = 1500\n")
            .resolve_limits_with(&sub_ms, Some(&LimitAllowance::default())),
        "call_timeout_ms",
    );
    assert_eq!(
        parse("")
            .resolve_limits_with(&sub_ms, Some(&LimitAllowance::default()))
            .unwrap()
            .call_timeout,
        sub_ms.call_timeout
    );
}

#[test]
fn file_allowance_does_not_lower_omitted_trusted_defaults() {
    let defaults = Limits {
        max_instances: 100,
        queue_capacity: 40,
        call_timeout: Duration::new(3, 125_000),
        max_payload_bytes: 9_000,
        memory_bytes: 6 * 1024 * 1024,
        max_history: 70,
        max_artifacts: 8,
        ..Limits::default()
    };
    let allowed = LimitAllowance {
        max_instances: Some(10),
        queue_capacity: Some(4),
        call_timeout: Some(Duration::from_millis(100)),
        max_payload_bytes: Some(100),
        memory_bytes: Some(1024 * 1024),
        max_history: Some(2),
    };
    assert_eq!(
        parse("[limits]\n")
            .resolve_limits_with(&defaults, Some(&allowed))
            .unwrap(),
        defaults,
        "omitted fields stay at trusted defaults above the file allowance"
    );

    let lowered = parse(
        "[limits]\n\
         max_instances = 7\n\
         queue_capacity = 4\n\
         call_timeout_ms = 100\n\
         max_payload_bytes = 50\n\
         memory_bytes = 4096\n\
         max_history = 0\n",
    )
    .resolve_limits_with(&defaults, Some(&allowed))
    .unwrap();
    assert_eq!(
        lowered,
        Limits {
            max_instances: 7,
            queue_capacity: 4,
            call_timeout: Duration::from_millis(100),
            max_payload_bytes: 50,
            memory_bytes: 4_096,
            max_history: 0,
            ..defaults.clone()
        }
    );
}

#[test]
fn exact_allowance_succeeds_and_one_past_reports_typed_units() {
    let defaults = Limits::default();
    let exact = [
        (
            "[limits]\nmax_instances = 4\n",
            LimitAllowance {
                max_instances: Some(4),
                ..LimitAllowance::default()
            },
            "max_instances",
        ),
        (
            "[limits]\nqueue_capacity = 4\n",
            LimitAllowance {
                queue_capacity: Some(4),
                ..LimitAllowance::default()
            },
            "queue_capacity",
        ),
        (
            "[limits]\nmax_payload_bytes = 4\n",
            LimitAllowance {
                max_payload_bytes: Some(4),
                ..LimitAllowance::default()
            },
            "max_payload_bytes",
        ),
        (
            "[limits]\nmemory_bytes = 4\n",
            LimitAllowance {
                memory_bytes: Some(4),
                ..LimitAllowance::default()
            },
            "memory_bytes",
        ),
        (
            "[limits]\nmax_history = 4\n",
            LimitAllowance {
                max_history: Some(4),
                ..LimitAllowance::default()
            },
            "max_history",
        ),
    ];
    for (text, allowed, field) in exact {
        let resolved = parse(text)
            .resolve_limits_with(&defaults, Some(&allowed))
            .unwrap();
        let value = match field {
            "max_instances" => resolved.max_instances,
            "queue_capacity" => resolved.queue_capacity,
            "max_payload_bytes" => resolved.max_payload_bytes,
            "memory_bytes" => resolved.memory_bytes,
            "max_history" => resolved.max_history,
            other => panic!("unexpected field {other}"),
        };
        assert_eq!(value, 4, "{field}");
    }
    let timeout = parse("[limits]\ncall_timeout_ms = 5\n")
        .resolve_limits_with(
            &defaults,
            Some(&LimitAllowance {
                call_timeout: Some(Duration::from_millis(5)),
                ..LimitAllowance::default()
            }),
        )
        .unwrap();
    assert_eq!(timeout.call_timeout, Duration::from_millis(5));

    let exceeded = [
        (
            "[limits]\nmax_instances = 5\n",
            LimitAllowance {
                max_instances: Some(4),
                ..LimitAllowance::default()
            },
            "max_instances",
            5u128,
            4u128,
            "items",
        ),
        (
            "[limits]\nqueue_capacity = 5\n",
            LimitAllowance {
                queue_capacity: Some(4),
                ..LimitAllowance::default()
            },
            "queue_capacity",
            5,
            4,
            "items",
        ),
        (
            "[limits]\nmax_payload_bytes = 5\n",
            LimitAllowance {
                max_payload_bytes: Some(4),
                ..LimitAllowance::default()
            },
            "max_payload_bytes",
            5,
            4,
            "bytes",
        ),
        (
            "[limits]\nmemory_bytes = 5\n",
            LimitAllowance {
                memory_bytes: Some(4),
                ..LimitAllowance::default()
            },
            "memory_bytes",
            5,
            4,
            "bytes",
        ),
        (
            "[limits]\nmax_history = 5\n",
            LimitAllowance {
                max_history: Some(4),
                ..LimitAllowance::default()
            },
            "max_history",
            5,
            4,
            "items",
        ),
    ];
    for (text, allowed, field, requested, maximum, unit) in exceeded {
        assert_exceeded(
            parse(text).resolve_limits_with(&defaults, Some(&allowed)),
            field,
            requested,
            maximum,
            unit,
        );
    }
    assert_exceeded(
        parse("[limits]\ncall_timeout_ms = 2\n").resolve_limits_with(
            &Limits {
                call_timeout: Duration::from_secs(30),
                ..defaults.clone()
            },
            Some(&LimitAllowance {
                call_timeout: Some(Duration::from_nanos(1_500_000)),
                ..LimitAllowance::default()
            }),
        ),
        "call_timeout_ms",
        2_000_000,
        1_500_000,
        "ns",
    );
}

#[test]
fn parse_read_and_public_mutation_reject_nonpositive_open_fields() {
    for field in [
        "max_instances",
        "queue_capacity",
        "max_payload_bytes",
        "memory_bytes",
    ] {
        assert_invalid_limit(
            RuntimeConfig::parse(&format!("[limits]\n{field} = 0\n")),
            field,
        );
        let path = scratch(field).join("runtime.toml");
        fs::write(&path, format!("[limits]\n{field} = 0\n")).unwrap();
        assert_invalid_limit(RuntimeConfig::read(&path), field);

        let mut edited = parse("");
        match field {
            "max_instances" => edited.limits.max_instances = Some(0),
            "queue_capacity" => edited.limits.queue_capacity = Some(0),
            "max_payload_bytes" => edited.limits.max_payload_bytes = Some(0),
            "memory_bytes" => edited.limits.memory_bytes = Some(0),
            other => panic!("unexpected field {other}"),
        }
        assert_invalid_limit(
            edited.resolve_limits_with(&Limits::default(), Some(&LimitAllowance::default())),
            field,
        );
    }
}

#[test]
fn unknown_closed_fields_bad_types_and_integer_ranges_are_syntax_errors() {
    for field in [
        "fuel",
        "fuel_yield_interval",
        "max_artifacts",
        "max_component_bytes",
        "max_method_bytes",
        "max_resource_handles",
        "max_nesting",
        "max_nested_calls",
        "call_timeout",
    ] {
        let text = format!("[limits]\n{field} = 1\n");
        match RuntimeConfig::parse(&text) {
            Err(error @ ManagementError::ConfigSyntax(_)) => {
                assert!(
                    error.to_string().contains(field),
                    "{field} syntax error lost the field name: {error}"
                );
            }
            other => panic!("{field} must be a syntax error, got {other:?}"),
        }
    }
    let path = scratch("closed-field").join("runtime.toml");
    fs::write(&path, "[limits]\nfuel = 1\n").unwrap();
    assert!(matches!(
        RuntimeConfig::read(&path),
        Err(ManagementError::ConfigSyntax(_))
    ));

    for text in [
        "[limits]\nmax_instances = -1\n",
        "[limits]\nmax_instances = 1.5\n",
        "[limits]\nmax_instances = \"1\"\n",
        "[limits]\nmax_instances = true\n",
        "[limits]\ncall_timeout_ms = -1\n",
        "[limits]\ncall_timeout_ms = 1.0\n",
        "[limits]\nmemory_bytes = \"65536\"\n",
        // 2^64 does not fit u64 or usize.
        "[limits]\nmax_instances = 18446744073709551616\n",
        "[limits]\ncall_timeout_ms = 18446744073709551616\n",
    ] {
        assert!(
            matches!(
                RuntimeConfig::parse(text),
                Err(ManagementError::ConfigSyntax(_))
            ),
            "{text}"
        );
    }

    // toml 1.1 stores integers as text and visits u64 when the literal does not
    // fit i64. 2^63 is therefore a lossless u64, not a syntax error. Only values
    // outside the destination type are rejected; no extra numeric cap is applied.
    let two_pow_63 = 1u64 << 63;
    let parsed = RuntimeConfig::parse(&format!("[limits]\ncall_timeout_ms = {two_pow_63}\n"))
        .unwrap_or_else(|error| panic!("2^63 milliseconds must parse as u64: {error}"));
    assert_eq!(parsed.limits.call_timeout_ms, Some(two_pow_63));
    let parsed = RuntimeConfig::parse(&format!("[limits]\ncall_timeout_ms = {}\n", u64::MAX))
        .unwrap_or_else(|error| panic!("u64::MAX milliseconds must parse: {error}"));
    assert_eq!(parsed.limits.call_timeout_ms, Some(u64::MAX));

    let parsed = RuntimeConfig::parse(&format!("[limits]\nmax_instances = {}\n", usize::MAX))
        .unwrap_or_else(|error| panic!("usize::MAX must parse into a usize field: {error}"));
    assert_eq!(parsed.limits.max_instances, Some(usize::MAX));
    let usize_overflow = (usize::MAX as u128) + 1;
    let overflow = format!("[limits]\nmax_instances = {usize_overflow}\n");
    assert!(
        matches!(
            RuntimeConfig::parse(&overflow),
            Err(ManagementError::ConfigSyntax(_))
        ),
        "usize overflow must be a syntax error: {overflow}"
    );
    match usize::try_from(two_pow_63) {
        Ok(value) => {
            let parsed = RuntimeConfig::parse(&format!("[limits]\nmax_instances = {two_pow_63}\n"))
                .unwrap_or_else(|error| panic!("2^63 fits usize and must parse: {error}"));
            assert_eq!(parsed.limits.max_instances, Some(value));
        }
        Err(_) => {
            let text = format!("[limits]\nmax_instances = {two_pow_63}\n");
            assert!(
                matches!(
                    RuntimeConfig::parse(&text),
                    Err(ManagementError::ConfigSyntax(_))
                ),
                "2^63 exceeds this target's usize and must be a syntax error"
            );
        }
    }
}

#[test]
fn resolve_has_no_side_effects_and_assembly_ignores_limits() {
    let defaults = Limits {
        queue_capacity: 2,
        max_instances: 8,
        ..Limits::default()
    };
    let allowed = LimitAllowance {
        queue_capacity: Some(1),
        max_instances: Some(1),
        ..LimitAllowance::default()
    };
    let mut config = parse(
        "roots = [\"solo\"]\n\
         [[instances]]\n\
         name = \"solo\"\n\
         package = { id = \"pkg.missing\", version = \"1.0.0\" }\n\
         [limits]\n\
         queue_capacity = 9\n",
    );
    let missing = scratch("missing-package").join("absent");
    config.collections.push(missing.clone());
    let defaults_before = defaults.clone();
    let allowed_before = allowed.clone();
    let limits_before = config.limits.clone();
    let collections_before = config.collections.clone();
    let roots_before = config.roots.clone();
    let existing_before = config.allow_existing.clone();
    let instance_before = config.instances[0].name.clone();
    assert_exceeded(
        config.resolve_limits_with(&defaults, Some(&allowed)),
        "queue_capacity",
        9,
        1,
        "items",
    );
    assert_eq!(defaults, defaults_before);
    assert_eq!(allowed, allowed_before);
    assert_eq!(config.limits, limits_before);
    assert_eq!(config.collections, collections_before);
    assert_eq!(config.roots, roots_before);
    assert_eq!(config.allow_existing, existing_before);
    assert_eq!(config.instances[0].name, instance_before);
    assert!(!missing.exists());
    assert!(config.instances[0].package.id == "pkg.missing");

    config.limits.queue_capacity = None;
    config.limits.max_instances = Some(1);
    let resolved = config
        .resolve_limits_with(&defaults, Some(&allowed))
        .unwrap();
    assert_eq!(resolved.max_instances, 1);
    assert_eq!(resolved.queue_capacity, defaults.queue_capacity);
    assert_eq!(defaults.queue_capacity, 2);

    let mut kernel = Kernel::new(defaults.clone()).unwrap();
    let artifact = kernel
        .install(provider_manifest("p"), &component(""))
        .unwrap();
    let id = activate(&mut kernel, vec![spec("p", artifact)]).unwrap()[0];
    let shrinking = parse(
        "roots = [\"solo\"]\n\
         [limits]\n\
         queue_capacity = 1\n",
    );
    shrinking
        .assembly_request(&kernel, &[])
        .expect("assembly request succeeds; file limits are not applied to this kernel");
    let handle = kernel.capability(id, "echo").unwrap();
    assert!(kernel.submit(&handle, "record", b"a".to_vec()).is_ok());
    assert!(kernel.submit(&handle, "record", b"b".to_vec()).is_ok());
    assert_eq!(
        kernel.submit(&handle, "record", b"c".to_vec()).unwrap_err(),
        Error::QueueFull
    );
    assert_eq!(kernel.snapshot(id).unwrap().queued, 2);

    let empty = parse("[limits]\nmax_instances = 1\n");
    assert!(matches!(
        empty.assembly_request(&kernel, &[]),
        Err(ManagementError::Assembly(AssemblyError::EmptyRoots))
    ));
    assert_eq!(kernel.snapshot(id).unwrap().queued, 2);

    let path = scratch("unapproved").join("runtime.toml");
    fs::write(&path, "[limits]\nmax_payload_bytes = 999999\n").unwrap();
    let read = RuntimeConfig::read(&path).unwrap();
    assert_eq!(read.limits.max_payload_bytes, Some(999_999));
    assert_not_allowed(
        read.resolve_limits_with(&Limits::default(), Some(&LimitAllowance::default())),
        "max_payload_bytes",
    );
}

#[test]
fn invalid_defaults_use_the_same_rules_as_kernel_new() {
    let mut invalid = Vec::new();
    for apply in [
        zero_usize(|limits| &mut limits.max_artifacts),
        zero_usize(|limits| &mut limits.max_instances),
        zero_usize(|limits| &mut limits.queue_capacity),
        zero_usize(|limits| &mut limits.max_resource_handles),
        zero_usize(|limits| &mut limits.memory_bytes),
        zero_usize(|limits| &mut limits.max_component_bytes),
        zero_usize(|limits| &mut limits.max_payload_bytes),
        zero_usize(|limits| &mut limits.max_method_bytes),
        zero_usize(|limits| &mut limits.max_nesting),
    ] {
        invalid.push(apply());
    }
    invalid.push(Limits {
        fuel: 0,
        ..Limits::default()
    });
    invalid.push(Limits {
        fuel_yield_interval: 0,
        ..Limits::default()
    });
    invalid.push(Limits {
        fuel: 10,
        fuel_yield_interval: 11,
        ..Limits::default()
    });

    for limits in invalid {
        let from_new = match Kernel::new(limits.clone()) {
            Err(Error::InvalidLimits(message)) => message,
            other => panic!("Kernel::new should reject {limits:?}, got {other:?}"),
        };
        let mut config = parse("[limits]\nmax_instances = 1\n");
        config.limits.max_instances = Some(0);
        match config.resolve_limits_with(
            &limits,
            Some(&LimitAllowance {
                max_instances: Some(1),
                ..LimitAllowance::default()
            }),
        ) {
            Err(ManagementError::Kernel(Error::InvalidLimits(message))) => {
                assert_eq!(message, from_new, "{limits:?}");
            }
            other => panic!("resolve should report the same default error, got {other:?}"),
        }
    }

    let legal = Limits {
        max_history: 0,
        max_nested_calls: 0,
        call_timeout: Duration::ZERO,
        ..Limits::default()
    };
    assert!(Kernel::new(legal.clone()).is_ok());
    assert_eq!(
        parse("")
            .resolve_limits_with(&legal, Some(&LimitAllowance::default()))
            .unwrap(),
        legal
    );
}

fn zero_usize(slot: fn(&mut Limits) -> &mut usize) -> impl Fn() -> Limits {
    move || {
        let mut limits = Limits::default();
        *slot(&mut limits) = 0;
        limits
    }
}

#[test]
fn resolved_queue_limit_is_enforced_before_drive() {
    let defaults = Limits {
        queue_capacity: 8,
        ..Limits::default()
    };
    let allowed = LimitAllowance {
        queue_capacity: Some(1),
        ..LimitAllowance::default()
    };
    let mut kernel = kernel_from_resolved("[limits]\nqueue_capacity = 1\n", &defaults, &allowed);
    let id = install_one(&mut kernel, "queued");
    let handle = kernel.capability(id, "echo").unwrap();
    let waiting = kernel.submit(&handle, "record", b"a".to_vec()).unwrap();
    let snapshot = kernel.snapshot(id).unwrap();
    assert_eq!(snapshot.queued, 1);
    assert!(!snapshot.in_flight);
    assert_eq!(
        kernel.submit(&handle, "record", b"b".to_vec()).unwrap_err(),
        Error::QueueFull
    );
    assert_eq!(kernel.snapshot(id).unwrap().queued, 1);
    drop(waiting);
}

#[test]
fn resolved_instance_limit_rejects_a_second_real_instance() {
    let defaults = Limits {
        max_instances: 8,
        ..Limits::default()
    };
    let allowed = LimitAllowance {
        max_instances: Some(1),
        ..LimitAllowance::default()
    };
    let mut kernel = kernel_from_resolved("[limits]\nmax_instances = 1\n", &defaults, &allowed);
    let artifact = kernel
        .install(provider_manifest("p"), &component(""))
        .unwrap();
    activate(&mut kernel, vec![spec("one", artifact)]).unwrap();
    assert_eq!(
        activate(&mut kernel, vec![spec("two", artifact)]).unwrap_err(),
        Error::ResourceLimit("instances".into())
    );
}

#[test]
fn resolved_payload_limit_rejects_before_the_guest_runs() {
    let defaults = Limits {
        max_payload_bytes: 1024,
        ..Limits::default()
    };
    let allowed = LimitAllowance {
        max_payload_bytes: Some(4),
        ..LimitAllowance::default()
    };
    let mut kernel = kernel_from_resolved("[limits]\nmax_payload_bytes = 4\n", &defaults, &allowed);
    let id = install_one(&mut kernel, "payload");
    let handle = kernel.capability(id, "echo").unwrap();
    assert_eq!(
        kernel
            .submit(&handle, "echo", vec![1, 2, 3, 4, 5])
            .unwrap_err(),
        Error::PayloadTooLarge {
            limit: 4,
            actual: 5
        }
    );
    assert_eq!(kernel.snapshot(id).unwrap().queued, 0);
    assert!(kernel.submit(&handle, "echo", vec![1, 2, 3, 4]).is_ok());
    let snapshot = kernel.snapshot(id).unwrap();
    assert_eq!(snapshot.queued, 1);
    assert!(!snapshot.in_flight);
}

#[test]
fn resolved_zero_deadline_rejects_before_guest_entry() {
    let defaults = Limits {
        call_timeout: Duration::from_secs(30),
        ..Limits::default()
    };
    let mut counted = kernel_from_resolved("", &defaults, &LimitAllowance::default());
    let counted_id = install_one(&mut counted, "counted");
    assert_eq!(
        call(&mut counted, counted_id, "record", b"x").unwrap(),
        b"provider:1:x"
    );
    assert_eq!(
        call(&mut counted, counted_id, "count", b"").unwrap(),
        1u32.to_le_bytes()
    );

    let allowed = LimitAllowance {
        call_timeout: Some(Duration::ZERO),
        ..LimitAllowance::default()
    };
    let mut kernel = kernel_from_resolved("[limits]\ncall_timeout_ms = 0\n", &defaults, &allowed);
    let id = install_one(&mut kernel, "expired");
    assert_eq!(
        call(&mut kernel, id, "panic", b"").unwrap_err(),
        Error::DeadlineExceeded
    );
    let snapshot = kernel.snapshot(id).unwrap();
    assert_eq!(snapshot.phase, Phase::Running);
    assert!(snapshot.termination.is_none());
    assert!(!snapshot.in_flight);
    assert_eq!(
        call(&mut kernel, id, "record", b"x").unwrap_err(),
        Error::DeadlineExceeded
    );
    assert_eq!(kernel.snapshot(id).unwrap().phase, Phase::Running);
}

#[test]
fn resolved_history_limit_evicts_the_oldest_ended_instance() {
    let defaults = Limits {
        max_history: 8,
        ..Limits::default()
    };
    let allowed = LimitAllowance {
        max_history: Some(1),
        ..LimitAllowance::default()
    };
    let mut kernel = kernel_from_resolved("[limits]\nmax_history = 1\n", &defaults, &allowed);
    let artifact = kernel
        .install(provider_manifest("p"), &component(""))
        .unwrap();
    let first = activate(&mut kernel, vec![spec("first", artifact)]).unwrap()[0];
    let second = activate(&mut kernel, vec![spec("second", artifact)]).unwrap()[0];
    stop(&mut kernel, first).unwrap();
    assert_eq!(kernel.snapshot(first).unwrap().phase, Phase::Ended);
    stop(&mut kernel, second).unwrap();
    assert_eq!(kernel.snapshot(first).unwrap_err(), Error::UnknownInstance);
    assert_eq!(kernel.snapshot(second).unwrap().phase, Phase::Ended);
}

#[test]
fn resolved_memory_limit_traps_an_actual_memory_grow() {
    const PAGE: u32 = 65_536;
    const FOUR_MIB: usize = 4 * 1024 * 1024;
    const EIGHT_MIB: usize = 8 * 1024 * 1024;
    let defaults = Limits {
        memory_bytes: 1024 * 1024,
        ..Limits::default()
    };
    let allowed = LimitAllowance {
        memory_bytes: Some(EIGHT_MIB),
        ..LimitAllowance::default()
    };
    let wide_limits = parse(&format!("[limits]\nmemory_bytes = {EIGHT_MIB}\n"))
        .resolve_limits_with(&defaults, Some(&allowed))
        .unwrap();
    assert_eq!(wide_limits.memory_bytes, EIGHT_MIB);
    assert_eq!(wide_limits.fuel, defaults.fuel);
    let mut wide = Kernel::new(wide_limits).unwrap();
    let wide_id = install_one(&mut wide, "wide-memory");
    let initial = memory_pages(&mut wide, wide_id);
    let four_mib_pages = (FOUR_MIB / (PAGE as usize)) as u32;
    assert!(
        initial < four_mib_pages,
        "initial memory is {initial} pages; a 4MiB file limit would not be distinct from initial memory"
    );
    let target_pages = four_mib_pages + 1;
    let delta = target_pages - initial;
    let desired = (target_pages as usize) * (PAGE as usize);
    assert!(desired > FOUR_MIB && desired <= EIGHT_MIB);
    let payload = delta.to_le_bytes();
    let previous = call(&mut wide, wide_id, "memory-grow", &payload).unwrap();
    assert_eq!(
        u32::from_le_bytes(previous.as_slice().try_into().unwrap()),
        initial
    );
    assert_eq!(memory_pages(&mut wide, wide_id), target_pages);

    let narrow_limits = parse(&format!("[limits]\nmemory_bytes = {FOUR_MIB}\n"))
        .resolve_limits_with(&defaults, Some(&allowed))
        .unwrap();
    assert_eq!(narrow_limits.memory_bytes, FOUR_MIB);
    assert_eq!(narrow_limits.fuel, defaults.fuel);
    let mut narrow = Kernel::new(narrow_limits).unwrap();
    let narrow_id = install_one(&mut narrow, "narrow-memory");
    assert_eq!(memory_pages(&mut narrow, narrow_id), initial);
    match call(&mut narrow, narrow_id, "memory-grow", &payload) {
        Err(Error::Fault {
            kind: FaultKind::Trap,
            ..
        }) => {}
        Err(Error::Fault {
            kind: FaultKind::ExecutionBudget,
            ..
        }) => panic!("same grow request must not be an execution-budget fault"),
        other => panic!("4MiB file limit should trap memory.grow, got {other:?}"),
    }
    let trapped = narrow.snapshot(narrow_id).unwrap();
    assert_eq!(trapped.phase, Phase::Ended);
    assert_eq!(trapped.termination, Some(Termination::Faulted));
}

fn memory_pages(kernel: &mut Kernel, id: InstanceId) -> u32 {
    let bytes = call(kernel, id, "memory-size", &[]).unwrap_or_else(|error| {
        panic!("memory-size failed before grow, so this is not a grow-limit result: {error}")
    });
    let pages = u32::from_le_bytes(bytes.as_slice().try_into().unwrap_or_else(|_| {
        panic!("memory-size returned {bytes:?}, not a page count");
    }));
    assert!(pages > 0, "wasm linear memory must already be instantiated");
    pages
}

#[test]
fn every_millisecond_timeout_resolves_and_submit_checks_the_clock() {
    let mut config = parse("[limits]\ncall_timeout_ms = 0\n");
    config.limits.call_timeout_ms = Some(u64::MAX);
    let allowed = LimitAllowance {
        call_timeout: Some(Duration::from_millis(u64::MAX)),
        ..LimitAllowance::default()
    };
    let resolved = config
        .resolve_limits_with(&Limits::default(), Some(&allowed))
        .unwrap_or_else(|error| panic!("u64::MAX milliseconds must resolve: {error}"));
    assert_eq!(resolved.call_timeout, Duration::from_millis(u64::MAX));
    let timeout = resolved.call_timeout;
    let mut kernel = Kernel::new(resolved).unwrap();
    let id = install_one(&mut kernel, "far-deadline");
    let handle = kernel.capability(id, "echo").unwrap();
    // u64::MAX milliseconds is centuries beyond any clock step this test can take.
    let representable = Instant::now().checked_add(timeout).is_some();
    let submitted = kernel.submit(&handle, "echo", Vec::new());
    if representable {
        let operation = submitted.expect("a representable deadline must be admitted");
        let output = futures::executor::block_on(support::wait(&mut kernel, operation))
            .expect("admitted echo must complete");
        assert!(output.is_empty());
    } else {
        assert_eq!(
            submitted
                .expect_err("an unrepresentable deadline is rejected by the existing clock check"),
            Error::InvalidLimits("call deadline is outside the clock range".into())
        );
    }
    let snapshot = kernel.snapshot(id).unwrap();
    assert_eq!(snapshot.phase, Phase::Running);
    assert_eq!(snapshot.queued, 0);
    assert!(!snapshot.in_flight);
}

#[test]
fn collection_conversion_is_pure_and_rejects_duplicate_index_identities() {
    let root = scratch("collection-conversion");
    let package = root.join("pkg");
    let manifest = toml::to_string(&provider_manifest("pkg.indexed")).unwrap();
    support::write_package(&package, &manifest, &component(""));
    let path = package.join("collection.toml");
    let collection = ostler::PluginCollection::read(
        &path, &ostler::CollectionLimits::default(),
    ).unwrap();
    let duplicate = ostler::PluginCollection::read(
        &path, &ostler::CollectionLimits::default(),
    ).unwrap();
    let config = RuntimeConfig {
        collections: vec![path.clone()],
        roots: vec!["indexed".into()],
        instances: vec![ostler::RuntimeInstance {
            name: "indexed".into(),
            package: ostler::PackageId {
                id: "pkg.indexed".into(),
                version: "1.0.0".parse().unwrap(),
            },
            bindings: Default::default(),
        }],
        ..RuntimeConfig::default()
    };
    fs::remove_file(path).unwrap();
    fs::remove_file(package.join("plugin.toml")).unwrap();
    fs::remove_file(package.join("plugin.wasm")).unwrap();
    let kernel = Kernel::new(Limits::default()).unwrap();
    let request = config.assembly_request(&kernel, std::slice::from_ref(&collection)).unwrap();
    let plan = kernel.assemble(request).unwrap();
    assert_eq!(plan.starts().len(), 1);
    assert!(matches!(&plan.starts()[0].source, ostler::PluginSource::Package(_)));
    assert!(kernel.packages().is_empty());
    assert!(kernel.instances().is_empty());
    assert!(matches!(
        config.assembly_request(&kernel, &[collection, duplicate]),
        Err(ManagementError::DuplicatePackage(package)) if package.id == "pkg.indexed"
    ));
}

#[test]
fn removed_package_directory_field_is_not_a_configuration_alias() {
    assert!(matches!(
        RuntimeConfig::parse("packages = [\"pkg\"]\n"),
        Err(ManagementError::ConfigSyntax(_))
    ));
}
