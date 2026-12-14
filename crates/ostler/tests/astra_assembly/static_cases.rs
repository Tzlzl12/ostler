use super::*;
use BindingDirective::{Auto, Bind, Unbound};
use ostler::{MatchError, assembly::BindingFailure};

fn directed(name: &str, info: &ComponentInfo, directive: BindingDirective) -> Candidate {
    let mut candidate = member(name, info);
    candidate.directives.push(("data".into(), directive));
    candidate
}

fn bind(name: &str) -> BindingDirective {
    Bind(BindingTarget::New(key(name)))
}

fn edge(plan: &AssemblyPlan, consumer: &str, provider: &str) {
    let member = plan
        .members()
        .iter()
        .find(|m| m.key() == &key(consumer))
        .unwrap();
    assert!(
        matches!(member.bindings(), [(alias, BindingTarget::New(target))]
        if &**alias == "data" && target == &key(provider))
    );
}

// AS-T01–02
#[test]
fn roots_must_be_nonempty_distinct_and_known_and_keys_cannot_shadow() {
    let engine = Engine::new().unwrap();
    let info = provider(&engine);
    for roots in [&[][..], &["absent"], &["a", "a"]] {
        assert!(matches!(
            plan(vec![member("a", &info)], roots),
            Err(AssemblyError::InvalidInput { .. })
        ));
    }
    assert!(matches!(
        plan(
            vec![
                member("root", &info),
                member("unused", &info),
                member("unused", &info)
            ],
            &["root"]
        ),
        Err(AssemblyError::InvalidInput { .. })
    ));
}

// AS-T03–05, AS-T13, AS-T18, AS-T52
#[test]
fn same_content_and_label_remain_distinct_roots_sharing_exactly_one_provider() {
    let engine = Engine::new().unwrap();
    let info = consumer(&engine, "required");
    let store = provider(&engine);
    drop(engine);
    let label = Label::new("same").unwrap();
    let mut candidates = vec![member("a", &info), member("b", &info), member("p", &store)];
    for c in &mut candidates {
        c.label = Some(label.clone());
    }
    let result = plan(candidates, &["b", "a"]).unwrap();
    assert_eq!(result.runtime(), None);
    assert_eq!(result.members().len(), 3);
    for m in result.members() {
        assert_eq!(m.label(), Some(&label));
        assert_eq!(
            m.expected(),
            if m.key() == &key("p") { &store } else { &info }
        );
    }
    edge(&result, "a", "p");
    edge(&result, "b", "p");
    assert!(
        result
            .members()
            .iter()
            .any(|m| m.key() == &key("p") && m.bindings().is_empty())
    );
}

// AS-T11–12. Unknown alias and missing dependency are semantic. Repeated
// directives are structural, even for a candidate unreachable from the roots.
#[test]
fn only_semantic_resolution_is_deferred_until_selection() {
    let engine = Engine::new().unwrap();
    let root = inspect(&engine, vec![], vec![]);
    let orphan = consumer(&engine, "required");
    let mut unused = member("unused", &orphan);
    unused.directives.push(("unknown".into(), Unbound));
    let result = plan(
        vec![member("r", &root), unused, member("missing", &orphan)],
        &["r"],
    )
    .unwrap();
    assert_eq!(result.members().len(), 1);
    let mut duplicate = directed("unused", &orphan, Auto);
    duplicate.directives.push(("data".into(), Unbound));
    assert!(matches!(
        plan(vec![member("r", &root), duplicate], &["r"]),
        Err(AssemblyError::InvalidInput { .. })
    ));
}

// AS-T14–16, AS-T18
#[test]
fn optional_only_searches_when_asked_and_does_not_suppress_ambiguity() {
    let engine = Engine::new().unwrap();
    let c = consumer(&engine, "optional");
    let p = provider(&engine);
    for candidate in [member("c", &c), directed("c", &c, Unbound)] {
        let result = plan(vec![candidate, member("p", &p), member("q", &p)], &["c"]).unwrap();
        assert_eq!(result.members().len(), 1);
        assert!(result.members()[0].bindings().is_empty());
    }
    let auto = || directed("c", &c, Auto);
    assert!(
        plan(vec![auto()], &["c"]).unwrap().members()[0]
            .bindings()
            .is_empty()
    );
    edge(
        &plan(vec![auto(), member("p", &p)], &["c"]).unwrap(),
        "c",
        "p",
    );
    assert!(matches!(
        plan(vec![auto(), member("p", &p), member("q", &p)], &["c"]),
        Err(AssemblyError::AmbiguousProviders {
            count: 2,
            truncated: false,
            ..
        })
    ));
}

// AS-T13–15, AS-T18. Explicit entries can be sparse and in caller order.
#[test]
fn interleaved_defaults_do_not_shift_directives_onto_neighboring_aliases() {
    let engine = Engine::new().unwrap();
    let imports = ["z", "b", "m", "a", "k"]
        .into_iter()
        .map(|alias| {
            let mut value = import("store", if alias == "k" { "required" } else { "optional" });
            value["alias"] = json!(alias);
            value
        })
        .collect();
    let mut c = member("c", &inspect(&engine, imports, vec![]));
    c.directives = vec![("z".into(), bind("p")), ("b".into(), Auto)];
    let result = plan(vec![c, member("p", &provider(&engine))], &["c"]).unwrap();
    let c = result
        .members()
        .iter()
        .find(|m| m.key() == &key("c"))
        .unwrap();
    assert_eq!(c.bindings().len(), 3);
    for ((alias, target), expected) in c.bindings().iter().zip(["b", "k", "z"]) {
        assert_eq!(&**alias, expected);
        assert_eq!(target, &BindingTarget::New(key("p")));
    }
}

// AS-T17–21
#[test]
fn exact_build_identity_and_every_requested_method_are_required() {
    let engine = Engine::new().unwrap();
    let c = consumer(&engine, "required");
    let wrong = export("store", "1.0.0+blue", &["read", "write"]);
    let partial = export("store", "1.0.0+red", &["read"]);
    let wrong_version = inspect(&engine, vec![], vec![wrong.clone()]);
    let incomplete = inspect(&engine, vec![], vec![partial.clone()]);
    let both = inspect(&engine, vec![], vec![wrong.clone(), partial]);
    for bad in [&wrong_version, &incomplete, &both] {
        let result = plan(vec![directed("c", &c, Auto), member("bad", bad)], &["c"]);
        assert!(
            matches!(result,Err(AssemblyError::MissingProvider{consumer,alias,capability:Some(id),..})
            if consumer == key("c") && &*alias == "data" && id.to_string()=="store@1.0.0+red")
        );
    }
    let complete = inspect(
        &engine,
        vec![],
        vec![
            wrong,
            export("store", "1.0.0+red", &["write", "read", "delete"]),
        ],
    );
    let result = plan(
        vec![
            member("c", &c),
            member("bad", &both),
            member("ok", &complete),
        ],
        &["c"],
    )
    .unwrap();
    edge(&result, "c", "ok");
}

// AS-T22–23. A valid alternative is available in every negative Bind case.
#[test]
fn explicit_directives_cannot_fall_back_or_silently_disappear() {
    let engine = Engine::new().unwrap();
    let optional = consumer(&engine, "optional");
    let required = consumer(&engine, "required");
    let p = provider(&engine);
    let partial = inspect(
        &engine,
        vec![],
        vec![export("store", "1.0.0+red", &["read"])],
    );
    for (target, expected) in [
        ("missing", BindingFailure::UnknownTarget),
        (
            "bad",
            BindingFailure::Incompatible(MatchError::MissingMethod),
        ),
    ] {
        let result = plan(
            vec![
                directed("c", &optional, bind(target)),
                member("bad", &partial),
                member("ok", &p),
            ],
            &["c"],
        );
        let Err(AssemblyError::InvalidBinding {
            consumer,
            alias,
            capability: Some(id),
            reason,
        }) = result
        else {
            panic!("invalid Bind must not fall back")
        };
        assert_eq!(consumer, key("c"));
        assert_eq!(&*alias, "data");
        assert_eq!(id.to_string(), "store@1.0.0+red");
        assert_eq!(reason, expected);
    }
    let mut unknown = member("c", &optional);
    unknown.directives.push(("unknown".into(), Unbound));
    for (candidate, expected) in [
        (unknown, BindingFailure::UnknownAlias),
        (
            directed("c", &required, Unbound),
            BindingFailure::RequiredUnbound,
        ),
    ] {
        assert!(matches!(
            plan(vec![candidate, member("ok", &p)], &["c"]),
            Err(AssemblyError::InvalidBinding { reason, .. }) if reason == expected
        ));
    }
    let result = plan(
        vec![
            directed("c", &optional, bind("q")),
            member("p", &p),
            member("q", &p),
        ],
        &["c"],
    )
    .unwrap();
    edge(&result, "c", "q");
}

// AS-T24–25
#[test]
fn self_is_excluded_from_auto_and_rejected_for_bind() {
    let engine = Engine::new().unwrap();
    let c = inspect(
        &engine,
        vec![import("store", "required")],
        vec![export("store", "1.0.0+red", &["read", "write"])],
    );
    let p = provider(&engine);
    assert!(matches!(
        plan(vec![directed("c", &c, bind("c")), member("p", &p)], &["c"]),
        Err(AssemblyError::InvalidBinding {
            reason: BindingFailure::SelfBinding,
            ..
        })
    ));
    assert!(matches!(
        plan(vec![member("c", &c)], &["c"]),
        Err(AssemblyError::MissingProvider { .. })
    ));
    edge(
        &plan(vec![member("c", &c), member("p", &p)], &["c"]).unwrap(),
        "c",
        "p",
    );
}

// AS-T26, AS-T28
#[test]
fn already_selected_and_runnable_targets_get_no_preference() {
    let engine = Engine::new().unwrap();
    let c = consumer(&engine, "required");
    let p = provider(&engine);
    let broken = inspect(
        &engine,
        vec![import("absent", "required")],
        vec![export("store", "1.0.0+red", &["read", "write"])],
    );
    for alternative in [&p, &broken] {
        for reverse in [false, true] {
            let mut candidates = vec![
                member("c", &c),
                member("selected", &p),
                member("other", alternative),
            ];
            if reverse {
                candidates.reverse();
            }
            let result = plan(candidates, &["selected", "c"]);
            let Err(AssemblyError::AmbiguousProviders {
                consumer,
                alias,
                capability: Some(id),
                count,
                targets,
                truncated,
                ..
            }) = result
            else {
                panic!("expected both targets to qualify")
            };
            assert_eq!(consumer, key("c"));
            assert_eq!(&*alias, "data");
            assert_eq!(id.to_string(), "store@1.0.0+red");
            assert_eq!(count, 2);
            assert_eq!(targets.len(), 2);
            assert!(!truncated);
            for name in ["selected", "other"] {
                assert!(
                    targets
                        .iter()
                        .any(|t| matches!(t,BindingTarget::New(k) if k==&key(name)))
                );
            }
        }
    }
}

// AS-T27, AS-T48. The alternate provider is legal but cannot replace a fixed edge.
#[test]
fn cycle_reports_only_real_edges_without_rewriting_bindings() {
    let engine = Engine::new().unwrap();
    let node = |from, to| {
        inspect(
            &engine,
            vec![import(to, "required")],
            vec![export(from, "1.0.0+red", &["read", "write"])],
        )
    };
    let a = node("a", "store");
    let b = node("store", "a");
    let p = provider(&engine);
    let candidates = || {
        vec![
            directed("a", &a, bind("b")),
            member("b", &b),
            member("escape", &p),
        ]
    };
    let Err(AssemblyError::Cycle {
        path,
        truncated: false,
    }) = plan(candidates(), &["a"])
    else {
        panic!("expected complete cycle")
    };
    assert_eq!(path.len(), 2);
    for (from, to) in [("a", "b"), ("b", "a")] {
        assert!(
            path.iter()
                .any(|e| e.consumer == key(from) && &*e.alias == "data" && e.provider == key(to))
        );
    }
    let limits = PlanningLimits {
        max_diagnostics: 1,
        ..Default::default()
    };
    assert!(matches!(resolve(request(candidates(),&["a"]),&limits),
        Err(AssemblyError::Cycle{path,truncated:true}) if path.len()<=1));
}
