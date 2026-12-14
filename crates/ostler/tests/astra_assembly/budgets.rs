use super::*;
use std::time::Instant;

// AS-T12. Each limit has a positive control with the same request.
#[test]
fn whole_input_and_selected_member_limits_are_independent() {
    let engine = Engine::new().unwrap();
    let c = consumer(&engine, "required");
    let p = provider(&engine);
    let r = request(
        vec![member("c", &c), member("p", &p), member("unused", &c)],
        &["c"],
    );
    let limits = PlanningLimits {
        max_candidates: 3,
        max_roots: 1,
        max_members: 2,
        max_imports: 2,
        ..Default::default()
    };
    assert_eq!(resolve(r.clone(), &limits).unwrap().members().len(), 2);
    for reduced in [
        PlanningLimits {
            max_candidates: 2,
            ..limits.clone()
        },
        PlanningLimits {
            max_roots: 0,
            ..limits.clone()
        },
        PlanningLimits {
            max_members: 1,
            ..limits.clone()
        },
        PlanningLimits {
            max_imports: 1,
            ..limits.clone()
        },
        PlanningLimits {
            max_work: 0,
            ..limits.clone()
        },
    ] {
        assert!(matches!(
            resolve(r.clone(), &reduced),
            Err(AssemblyError::LimitExceeded { .. })
        ));
    }
    let mut unselected = request(vec![member("root", &p), member("unused", &c)], &["root"]);
    let mut limited = limits.clone();
    limited.contract.max_imports = 0;
    assert!(matches!(
        resolve(unselected.clone(), &limited),
        Err(AssemblyError::LimitExceeded { .. })
    ));
    let limited = PlanningLimits {
        max_bytes: 4096,
        ..limits
    };
    resolve(unselected.clone(), &limited).unwrap();
    unselected.candidates[1].label = Some(Label::new(&"x".repeat(4096)).unwrap());
    assert!(matches!(
        resolve(unselected, &limited),
        Err(AssemblyError::LimitExceeded { .. })
    ));
}

// AS-T46–47, joint 12. 64 roots x 64 imports x 256 candidates. The last root
// also provides the service. Its optional Auto imports cannot use itself.
// Decoys differ only in build identity (sparse) or the final method (dense).
fn workload(dense: bool) -> AssemblyRequest {
    let engine = Engine::new().unwrap();
    let methods: Vec<_> = (0..if dense { 15 } else { 1 })
        .map(|i| format!("m{i:02}"))
        .collect();
    let imports: Vec<_> = (0..64)
        .map(|i| {
            json!({
                "alias":format!("a{i:02}"),"name":"store","version":"1.0.0+red",
                "requirement":"optional","methods":methods
            })
        })
        .collect();
    let reader = inspect(&engine, imports.clone(), vec![]);
    let service = inspect(
        &engine,
        imports,
        vec![json!({
            "name":"store","version":"1.0.0+red","methods":methods
        })],
    );
    let decoy = if dense {
        let mut insufficient = methods.clone();
        insufficient[14] = "m15".into();
        json!({"name":"store","version":"1.0.0+red","methods":insufficient})
    } else {
        json!({"name":"store","version":"1.0.0+blue","methods":methods})
    };
    let other = inspect(&engine, vec![], vec![decoy]);
    let mut r = request(vec![], &[]);
    for i in 0..256 {
        let mut c = match i {
            0..63 => member(&format!("root{i}"), &reader),
            63 => member("service", &service),
            _ => member(&format!("decoy{i}"), &other),
        };
        if i < 64 {
            c.directives = (0..64)
                .map(|n| (format!("a{n:02}").into(), BindingDirective::Auto))
                .collect();
            r.roots.push(c.key.clone());
        }
        r.candidates.push(c);
    }
    r
}

fn verify_edges(plan: AssemblyPlan) {
    assert_eq!(plan.members().len(), 64);
    let service = key("service");
    for m in plan.members() {
        if m.key() == &service {
            assert!(m.bindings().is_empty());
        } else {
            assert_eq!(m.bindings().len(), 64);
            for (i, (alias, target)) in m.bindings().iter().enumerate() {
                assert_eq!(&**alias, format!("a{i:02}"));
                assert!(matches!(target, BindingTarget::New(k) if k==&service));
            }
        }
    }
}

#[test]
fn sparse_exact_build_index_fits_less_than_one_full_scan_per_import() {
    let r = workload(false);
    let limits = PlanningLimits::default();
    assert!(limits.max_work < 64 * 64 * 256);
    let input = r.clone();
    let start = Instant::now();
    let result = resolve(input, &limits).unwrap();
    let elapsed = start.elapsed();
    verify_edges(result);
    // Probe the public admission boundary instead of assuming an implementation cost model.
    let (mut low, mut high) = (0, limits.max_work);
    while low + 1 < high {
        let middle = (low + high) / 2;
        match resolve(
            r.clone(),
            &PlanningLimits {
                max_work: middle,
                ..limits.clone()
            },
        ) {
            Ok(_) => high = middle,
            Err(AssemblyError::LimitExceeded {
                resource: "work", ..
            }) => low = middle,
            Err(err) => panic!("unexpected budget error {err}"),
        }
    }
    eprintln!("AS-T46 sparse 64x64x256 work={high} elapsed={elapsed:?}");
}

#[test]
fn dense_bucket_must_finish_method_checks_or_fail_for_work() {
    let r = workload(true);
    let limits = PlanningLimits::default();
    let input = r.clone();
    let start = Instant::now();
    let result = resolve(input, &limits);
    eprintln!(
        "AS-T47 dense 64x64x256 cap={} elapsed={:?}",
        limits.max_work,
        start.elapsed()
    );
    assert!(
        matches!(result,Err(AssemblyError::LimitExceeded{resource:"work",limit}) if limit==limits.max_work)
    );
    let start = Instant::now();
    let result = resolve(
        r,
        &PlanningLimits {
            max_work: usize::MAX,
            ..limits
        },
    )
    .unwrap();
    eprintln!("AS-T47 dense full scan elapsed={:?}", start.elapsed());
    verify_edges(result);
}

// AS-T48. Tiny diagnostic lists cannot stop the search at the first match.
#[test]
fn ambiguity_counts_all_instances_but_retains_bounded_targets() {
    let engine = Engine::new().unwrap();
    let c = consumer(&engine, "required");
    let p = provider(&engine);
    let mut r = request(vec![member("c", &c)], &["c"]);
    for i in 0..100 {
        r.candidates
            .push(member(&format!("provider{i:02}{}", "x".repeat(80)), &p));
    }
    for limits in [
        PlanningLimits {
            max_diagnostics: 1,
            ..Default::default()
        },
        PlanningLimits {
            max_diagnostic_bytes: 1024,
            ..Default::default()
        },
    ] {
        let Err(AssemblyError::AmbiguousProviders {
            count,
            targets,
            truncated,
            ..
        }) = resolve(r.clone(), &limits)
        else {
            panic!("expected diagnostic with truncated targets")
        };
        assert_eq!(count, 100);
        assert!(truncated);
        assert!(targets.len() <= limits.max_diagnostics);
        assert!(targets.len() * 90 <= limits.max_diagnostic_bytes);
        let Err(AssemblyError::AmbiguousProviders { targets: again, .. }) =
            resolve(r.clone(), &limits)
        else {
            panic!("expected repeatable diagnostic")
        };
        assert_eq!(again, targets);
    }
    let tiny = PlanningLimits {
        max_diagnostic_bytes: 1,
        ..Default::default()
    };
    assert!(matches!(
        resolve(r, &tiny),
        Err(AssemblyError::LimitExceeded { .. })
    ));
}
