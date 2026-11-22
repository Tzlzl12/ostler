mod support;

use ostler::{
    AssemblyError, AssemblyPlan, AssemblyRequest, BindingTarget, Dependency, Error, InstanceSpec,
    Kernel, Limits, ManagementError, Manifest, Phase, PluginSource, ProviderCandidate,
};
use support::*;

fn kernel() -> Kernel {
    Kernel::new(Limits::default()).unwrap()
}

fn assert_init_failure(error: Error, name: &str) {
    let Error::ActivationFailed { at: ostler::ActivationSite::Init(instance), cause, cleanup } = error else {
        panic!("expected init failure of {name}, got {error:?}");
    };
    assert_eq!(instance.name, name);
    assert_eq!(*cause, Error::Application(b"init failed".to_vec()));
    assert!(cleanup.is_empty(), "{cleanup:?}");
}

fn activate_plan(k: &mut Kernel, plan: AssemblyPlan) -> ostler::Result<Vec<ostler::InstanceId>> {
    let names: Vec<_> = plan.starts().iter().map(|candidate| candidate.name.clone()).collect();
    let operation = k.prepare_activation(plan).map_err(|error| match error {
        ManagementError::Kernel(error) => error,
        other => panic!("unexpected preparation error: {other:?}"),
    })?;
    let enabled = futures::executor::block_on(wait(k, operation))?;
    Ok(names.iter().map(|name| enabled.instance(name).unwrap()).collect())
}

fn names(plan: &AssemblyPlan) -> Vec<&str> {
    plan.starts()
        .iter()
        .map(|spec| spec.name.as_str())
        .collect()
}

fn bound<'a>(plan: &'a AssemblyPlan, instance: &str, alias: &str) -> &'a BindingTarget {
    &plan
        .starts()
        .iter()
        .find(|spec| spec.name == instance)
        .unwrap()
        .bindings[alias]
        .target
}

fn versioned(name: &str, version: &str) -> Manifest {
    Manifest {
        id: name.into(),
        version: semver::Version::new(1, 0, 0),
        provides: [("echo".into(), fixture_capability(version, &[]))].into(),
        dependencies: Default::default(),
    }
}

fn caller(name: &str, requires: &str) -> Manifest {
    Manifest {
        id: name.into(),
        version: semver::Version::new(1, 0, 0),
        // A distinct version keeps the instance callable without making it an echo 1.0.0 provider.
        provides: [("echo".into(), fixture_capability("9.9.9", &["dep"]))].into(),
        dependencies: [(
            "dep".into(),
            Dependency {
                id: requires.into(),
                version: semver::Version::new(1, 0, 0),
                optional: false,
            },
        )]
        .into(),
    }
}

fn bridge(name: &str) -> Manifest {
    let mut manifest = caller(name, "echo");
    manifest
        .provides
        .insert("bridge".into(), fixture_capability("1.0.0", &["dep"]));
    manifest
}

fn dual_manifest() -> Manifest {
    Manifest {
        id: "dual".into(),
        version: semver::Version::new(1, 0, 0),
        provides: [(
            "echo".into(),
            fixture_capability("1.0.0", &["dep", "other"]),
        )]
        .into(),
        dependencies: [
            (
                "dep".into(),
                Dependency {
                    id: "echo".into(),
                    version: semver::Version::new(1, 0, 0),
                    optional: false,
                },
            ),
            (
                "other".into(),
                Dependency {
                    id: "echo".into(),
                    version: semver::Version::new(1, 0, 0),
                    optional: false,
                },
            ),
        ]
        .into(),
    }
}

fn absent(k: &Kernel, name: &str) -> bool {
    k.instances().iter().all(|item| item.name != name)
}

#[test]
fn unique_candidate_call_updates_provider_log_and_count() {
    let mut k = kernel();
    let provider = k
        .install(provider_manifest("provider"), &component(""))
        .unwrap();
    let consumer = k
        .install(consumer_manifest("consumer", false), &component("forward"))
        .unwrap();
    let hidden = k
        .install(provider_manifest("hidden"), &component(""))
        .unwrap();
    let plan = k
        .assemble(
            AssemblyRequest::new(["consumer"])
                .allow_start(spec("consumer", consumer))
                .allow_start(spec("provider", provider)),
        )
        .unwrap();
    assert_eq!(plan.roots(), ["consumer".to_string()].as_slice());
    assert_eq!(names(&plan), vec!["consumer", "provider"]);
    assert_eq!(
        bound(&plan, "consumer", "dep"),
        &BindingTarget::Batch("provider".into())
    );
    assert!(plan.reused().is_empty());
    assert!(k.instances().is_empty());
    let ids = activate_plan(&mut k, plan).unwrap();
    assert_eq!(k.snapshot(ids[0]).unwrap().name, "consumer");
    assert_eq!(k.snapshot(ids[1]).unwrap().name, "provider");
    assert_eq!(
        call(&mut k, ids[0], "record", b"via").unwrap(),
        b"provider:1:via"
    );
    assert_eq!(call(&mut k, ids[1], "log", b"").unwrap(), b"via\n");
    assert_eq!(
        call(&mut k, ids[1], "count", b"").unwrap(),
        1u32.to_le_bytes()
    );
    assert_eq!(call(&mut k, ids[0], "log", b"").unwrap(), b"");
    assert!(absent(&k, "hidden"));
    let _ = hidden;
}

#[test]
fn multihop_stamp_reaches_middle_and_leaf_with_dependency_first_plan() {
    let mut k = kernel();
    let leaf = k
        .install(provider_manifest("leaf"), &component(""))
        .unwrap();
    let mid = k.install(bridge("mid"), &component("stamp")).unwrap();
    let root = k
        .install(caller("root", "bridge"), &component("forward"))
        .unwrap();
    let plan = k
        .assemble(
            AssemblyRequest::new(["root"])
                .allow_start(spec("root", root))
                .allow_start(spec("mid", mid))
                .allow_start(spec("leaf", leaf)),
        )
        .unwrap();
    assert_eq!(names(&plan), vec!["root", "mid", "leaf"]);
    assert_eq!(
        plan.initialization_order(),
        ["leaf".to_string(), "mid".to_string(), "root".to_string()].as_slice()
    );
    assert_eq!(
        bound(&plan, "root", "dep"),
        &BindingTarget::Batch("mid".into())
    );
    assert_eq!(
        bound(&plan, "mid", "dep"),
        &BindingTarget::Batch("leaf".into())
    );
    let ids = activate_plan(&mut k, plan).unwrap();
    assert_eq!(
        [ids[0], ids[1], ids[2]].map(|id| k.snapshot(id).unwrap().name),
        ["root".to_string(), "mid".to_string(), "leaf".to_string()]
    );
    assert_eq!(
        call(&mut k, ids[0], "record", b"hop").unwrap(),
        b"provider:1:hop"
    );
    assert_eq!(call(&mut k, ids[1], "log", b"").unwrap(), b"stamp:hop\n");
    assert_eq!(
        call(&mut k, ids[1], "count", b"").unwrap(),
        1u32.to_le_bytes()
    );
    assert_eq!(call(&mut k, ids[2], "log", b"").unwrap(), b"hop\n");
    assert_eq!(
        call(&mut k, ids[2], "count", b"").unwrap(),
        1u32.to_le_bytes()
    );
    assert_eq!(call(&mut k, ids[0], "log", b"").unwrap(), b"");
}

#[test]
fn newly_ready_consumer_precedes_later_independent_candidate() {
    let mut k = kernel();
    let bytes = component("");
    let consumer = k.install(caller("consumer", "echo"), &bytes).unwrap();
    let provider = k.install(provider_manifest("provider"), &bytes).unwrap();

    let plan = k
        .assemble(
            AssemblyRequest::new(["consumer", "independent"])
                .allow_start(
                    spec("consumer", consumer).bind("dep", BindingTarget::Batch("provider".into())),
                )
                .allow_start(spec("provider", provider))
                .allow_start(spec("independent", provider)),
        )
        .unwrap();

    assert_eq!(
        plan.initialization_order(),
        ["provider", "consumer", "independent"]
    );
}

#[test]
fn shared_provider_starts_once_and_ids_follow_allow_start_not_topology() {
    let mut k = kernel();
    let shared = k
        .install(provider_manifest("shared"), &component(""))
        .unwrap();
    let left = k
        .install(caller("left", "echo"), &component("forward"))
        .unwrap();
    let right = k
        .install(caller("right", "echo"), &component("forward"))
        .unwrap();
    let plan = k
        .assemble(
            AssemblyRequest::new(["right", "left"])
                .allow_start(spec("left", left))
                .allow_start(spec("right", right))
                .allow_start(spec("shared", shared)),
        )
        .unwrap();
    assert_eq!(
        plan.roots(),
        ["right".to_string(), "left".to_string()].as_slice()
    );
    assert_eq!(names(&plan), vec!["left", "right", "shared"]);
    assert_eq!(
        plan.initialization_order(),
        [
            "shared".to_string(),
            "left".to_string(),
            "right".to_string()
        ]
        .as_slice()
    );
    assert_eq!(
        bound(&plan, "left", "dep"),
        &BindingTarget::Batch("shared".into())
    );
    assert_eq!(
        bound(&plan, "right", "dep"),
        &BindingTarget::Batch("shared".into())
    );
    let starts = plan.starts();
    assert_eq!(
        starts
            .iter()
            .map(|spec| spec.name.as_str())
            .collect::<Vec<_>>(),
        vec!["left", "right", "shared"]
    );
    assert!(matches!(&starts[0].source, PluginSource::Artifact(id) if *id == left));
    assert!(matches!(&starts[1].source, PluginSource::Artifact(id) if *id == right));
    assert!(matches!(&starts[2].source, PluginSource::Artifact(id) if *id == shared));
    let ids = activate_plan(&mut k, plan).unwrap();
    assert_eq!(k.snapshot(ids[0]).unwrap().name, "left");
    assert_eq!(k.snapshot(ids[1]).unwrap().name, "right");
    assert_eq!(k.snapshot(ids[2]).unwrap().name, "shared");
    assert_eq!(
        k.instances()
            .iter()
            .filter(|item| item.name == "shared" && item.phase == Phase::Running)
            .count(),
        1
    );
    assert_eq!(
        call(&mut k, ids[0], "record", b"L").unwrap(),
        b"provider:1:L"
    );
    assert_eq!(
        call(&mut k, ids[1], "record", b"R").unwrap(),
        b"provider:2:R"
    );
    assert_eq!(call(&mut k, ids[2], "log", b"").unwrap(), b"L\nR\n");
    assert_eq!(
        call(&mut k, ids[2], "count", b"").unwrap(),
        2u32.to_le_bytes()
    );
    assert_eq!(call(&mut k, ids[0], "log", b"").unwrap(), b"");
    assert_eq!(call(&mut k, ids[1], "log", b"").unwrap(), b"");
}

#[test]
fn existing_provider_keeps_state_and_later_provider_does_not_rebind() {
    let mut k = kernel();
    let bytes = component("");
    let old = k.install(provider_manifest("old"), &bytes).unwrap();
    let consumer = k
        .install(consumer_manifest("consumer", false), &component("forward"))
        .unwrap();
    let old_id = activate(&mut k, vec![spec("old", old)]).unwrap()[0];
    assert_eq!(
        call(&mut k, old_id, "record", b"kept").unwrap(),
        b"provider:1:kept"
    );
    let plan = k
        .assemble(
            AssemblyRequest::new(["consumer"])
                .allow_start(spec("consumer", consumer))
                .allow_existing(old_id),
        )
        .unwrap();
    assert_eq!(names(&plan), vec!["consumer"]);
    assert_eq!(plan.reused(), &[old_id]);
    assert_eq!(
        plan.initialization_order(),
        ["consumer".to_string()].as_slice()
    );
    assert_eq!(
        bound(&plan, "consumer", "dep"),
        &BindingTarget::Existing(old_id)
    );
    let ids = activate_plan(&mut k, plan).unwrap();
    assert_eq!(ids.len(), 1);
    assert_eq!(
        call(&mut k, ids[0], "record", b"via").unwrap(),
        b"provider:2:via"
    );
    assert_eq!(call(&mut k, old_id, "log", b"").unwrap(), b"kept\nvia\n");
    assert_eq!(
        call(&mut k, old_id, "count", b"").unwrap(),
        2u32.to_le_bytes()
    );
    let late = k.install(provider_manifest("late"), &bytes).unwrap();
    let late_id = activate(&mut k, vec![spec("late", late)]).unwrap()[0];
    assert_eq!(call(&mut k, late_id, "log", b"").unwrap(), b"");
    assert_eq!(
        call(&mut k, ids[0], "record", b"again").unwrap(),
        b"provider:3:again"
    );
    assert_eq!(
        call(&mut k, old_id, "log", b"").unwrap(),
        b"kept\nvia\nagain\n"
    );
    assert_eq!(
        call(&mut k, old_id, "count", b"").unwrap(),
        3u32.to_le_bytes()
    );
    assert_eq!(call(&mut k, late_id, "log", b"").unwrap(), b"");
    assert_eq!(
        call(&mut k, late_id, "count", b"").unwrap(),
        0u32.to_le_bytes()
    );
    assert_eq!(k.snapshot(old_id).unwrap().phase, Phase::Running);
    assert_eq!(k.snapshot(ids[0]).unwrap().phase, Phase::Running);
    assert_eq!(k.snapshot(late_id).unwrap().phase, Phase::Running);
}

#[test]
fn missing_provider_ignores_installed_but_unlisted_artifacts() {
    let mut k = kernel();
    let bytes = component("");
    let hidden = k.install(provider_manifest("hidden"), &bytes).unwrap();
    let consumer = k
        .install(consumer_manifest("consumer", false), &bytes)
        .unwrap();
    let error = k
        .assemble(AssemblyRequest::new(["consumer"]).allow_start(spec("consumer", consumer)))
        .unwrap_err();
    assert_eq!(
        error,
        AssemblyError::MissingProvider {
            instance: "consumer".into(),
            alias: "dep".into(),
            capability: Box::new(cap("echo", "1.0.0")),
        }
    );
    assert!(k.instances().is_empty());
    let _ = hidden;
}

#[test]
fn ambiguous_provider_lists_only_authorized_choices_by_name() {
    let mut k = kernel();
    let bytes = component("");
    let hidden = k.install(provider_manifest("hidden"), &bytes).unwrap();
    let mid = k.install(provider_manifest("mid"), &bytes).unwrap();
    let zeta = k.install(provider_manifest("zeta"), &bytes).unwrap();
    let alpha = k.install(provider_manifest("alpha"), &bytes).unwrap();
    let consumer = k
        .install(consumer_manifest("consumer", false), &bytes)
        .unwrap();
    let mid_id = activate(&mut k, vec![spec("mid", mid)]).unwrap()[0];
    let error = k
        .assemble(
            AssemblyRequest::new(["consumer"])
                .allow_start(spec("consumer", consumer))
                .allow_start(spec("zeta", zeta))
                .allow_start(spec("alpha", alpha))
                .allow_existing(mid_id),
        )
        .unwrap_err();
    let AssemblyError::AmbiguousProviders(ambiguities) = error else {
        panic!("expected provider choices, got {error:?}");
    };
    let [question] = ambiguities.as_slice() else {
        panic!("expected one ambiguity, got {ambiguities:?}");
    };
    assert_eq!(question.instance, "consumer");
    assert_eq!(question.alias, "dep");
    assert_eq!(question.capability, cap("echo", "1.0.0"));
    assert_eq!(
        question.candidates(),
        [
            ProviderCandidate {
                name: "alpha".into(),
                target: BindingTarget::Batch("alpha".into()),
            },
            ProviderCandidate {
                name: "mid".into(),
                target: BindingTarget::Existing(mid_id),
            },
            ProviderCandidate {
                name: "zeta".into(),
                target: BindingTarget::Batch("zeta".into()),
            },
        ]
    );
    assert!(question.choose("hidden").is_none());
    let answer = question.choose("mid").unwrap();
    assert!(answer.persistent_parts().is_none());
    let request = AssemblyRequest::new(["consumer"])
        .allow_start(spec("consumer", consumer))
        .allow_start(spec("alpha", alpha))
        .allow_start(spec("zeta", zeta))
        .allow_existing(mid_id)
        .with_provider_choices([answer]);
    let plan = k.assemble(request.clone()).unwrap();
    assert_eq!(bound(&plan, "consumer", "dep"), &BindingTarget::Existing(mid_id));
    let expanded = request.allow_start(spec("duplicate", hidden));
    let error = k.assemble(expanded).unwrap_err();
    assert!(matches!(error, AssemblyError::AmbiguousProviders(_)));
    assert!(absent(&k, "alpha"));
    assert!(absent(&k, "zeta"));
    assert!(absent(&k, "consumer"));
    assert!(absent(&k, "hidden"));
}

#[test]
fn choosing_a_branch_reveals_its_own_question_without_losing_the_first_answer() {
    let mut k = kernel();
    let bytes = component("");
    let mut manifest = caller("consumer", "bridge");
    manifest.provides.get_mut("echo").unwrap().version = "1.0.0".parse().unwrap();
    let consumer = k.install(manifest, &bytes).unwrap();
    let bridge = k.install(bridge("route"), &bytes).unwrap();
    let leaf = k.install(provider_manifest("leaf"), &bytes).unwrap();
    let request = AssemblyRequest::new(["consumer"])
        .allow_start(spec("consumer", consumer))
        .allow_start(spec("route-a", bridge))
        .allow_start(spec("route-b", bridge))
        .allow_start(spec("leaf-a", leaf))
        .allow_start(spec("leaf-b", leaf));
    let AssemblyError::AmbiguousProviders(first) = k.assemble(request.clone()).unwrap_err() else {
        panic!("expected a route choice");
    };
    let [route] = first.as_slice() else { panic!("only the root is determined") };
    assert_eq!(route.instance, "consumer");
    let selected_route = request.with_provider_choices([route.choose("route-a").unwrap()]);
    let AssemblyError::AmbiguousProviders(second) =
        k.assemble(selected_route.clone()).unwrap_err()
    else {
        panic!("expected a leaf choice for the selected route");
    };
    let [leaf] = second.as_slice() else { panic!("only route-a was selected") };
    assert_eq!(leaf.instance, "route-a");
    let cyclic = selected_route
        .clone()
        .with_provider_choices([leaf.choose("consumer").unwrap()]);
    assert!(matches!(
        k.assemble(cyclic),
        Err(AssemblyError::Kernel(Error::Cycle(_)))
    ));
    let plan = k
        .assemble(selected_route.with_provider_choices([leaf.choose("leaf-b").unwrap()]))
        .unwrap();
    assert_eq!(plan.initialization_order(), ["leaf-b", "route-a", "consumer"]);
}

#[test]
fn candidate_names_reject_duplicates_illegal_values_and_active_conflicts() {
    let mut k = kernel();
    let bytes = component("");
    let artifact = k.install(provider_manifest("p"), &bytes).unwrap();
    let duplicate = k
        .assemble(
            AssemblyRequest::new(["a"])
                .allow_start(spec("a", artifact))
                .allow_start(spec("a", artifact)),
        )
        .unwrap_err();
    assert_eq!(
        duplicate,
        AssemblyError::Kernel(Error::DuplicateInstance("a".into()))
    );
    let illegal = k
        .assemble(AssemblyRequest::new(["bad name"]).allow_start(spec("bad name", artifact)))
        .unwrap_err();
    assert_eq!(
        illegal,
        AssemblyError::Kernel(Error::InvalidManifest(
            "names must be 1..=128 visible ASCII bytes".into()
        ))
    );
    let too_long = "n".repeat(129);
    let long = k
        .assemble(
            AssemblyRequest::new(["ok"])
                .allow_start(spec("ok", artifact))
                .allow_start(spec(&too_long, artifact)),
        )
        .unwrap_err();
    assert_eq!(
        long,
        AssemblyError::Kernel(Error::InvalidManifest(
            "names must be 1..=128 visible ASCII bytes".into()
        ))
    );
    let live = activate(&mut k, vec![spec("live", artifact)]).unwrap()[0];
    let conflict = k
        .assemble(
            AssemblyRequest::new(["fresh"])
                .allow_start(spec("fresh", artifact))
                .allow_start(spec("live", artifact)),
        )
        .unwrap_err();
    assert_eq!(
        conflict,
        AssemblyError::Kernel(Error::DuplicateInstance("live".into()))
    );
    assert_eq!(k.snapshot(live).unwrap().phase, Phase::Running);
    assert!(absent(&k, "fresh"));
}

#[test]
fn unknown_artifact_and_stopped_existing_fail_before_selection() {
    let mut k = kernel();
    let mut other = kernel();
    let foreign_art = other
        .install(provider_manifest("foreign"), &component(""))
        .unwrap();
    let local = k
        .install(provider_manifest("local"), &component(""))
        .unwrap();
    let unknown_art = k
        .assemble(AssemblyRequest::new(["x"]).allow_start(spec("x", foreign_art)))
        .unwrap_err();
    assert_eq!(unknown_art, AssemblyError::Kernel(Error::UnknownArtifact));
    let id = activate(&mut k, vec![spec("local", local)]).unwrap()[0];
    stop(&mut k, id).unwrap();
    assert_eq!(k.snapshot(id).unwrap().phase, Phase::Ended);
    let consumer = k
        .install(consumer_manifest("consumer", false), &component(""))
        .unwrap();
    let stopped = k
        .assemble(
            AssemblyRequest::new(["consumer"])
                .allow_start(spec("consumer", consumer))
                .allow_existing(id),
        )
        .unwrap_err();
    assert_eq!(stopped, AssemblyError::Kernel(Error::Revoked));
    assert!(absent(&k, "consumer"));
}

#[test]
fn foreign_kernel_instance_is_not_an_authorized_provider() {
    let mut other = kernel();
    let foreign_art = other
        .install(provider_manifest("foreign"), &component(""))
        .unwrap();
    let foreign_id = activate(&mut other, vec![spec("foreign", foreign_art)]).unwrap()[0];
    let mut k = kernel();
    let consumer = k
        .install(consumer_manifest("consumer", false), &component(""))
        .unwrap();
    let error = k
        .assemble(
            AssemblyRequest::new(["consumer"])
                .allow_start(spec("consumer", consumer))
                .allow_existing(foreign_id),
        )
        .unwrap_err();
    assert_eq!(error, AssemblyError::Kernel(Error::UnknownInstance));
    assert!(k.instances().is_empty());
    assert_eq!(other.snapshot(foreign_id).unwrap().phase, Phase::Running);
}

#[test]
fn invalid_explicit_target_does_not_fall_back_to_the_eligible_candidate() {
    let mut k = kernel();
    let bytes = component("");
    let real = k.install(provider_manifest("real"), &bytes).unwrap();
    let newer = k.install(versioned("newer", "2.0.0"), &bytes).unwrap();
    let live = k.install(provider_manifest("live"), &bytes).unwrap();
    let consumer = k
        .install(consumer_manifest("consumer", false), &bytes)
        .unwrap();
    let live_id = activate(&mut k, vec![spec("live", live)]).unwrap()[0];
    let missing_target = k
        .assemble(
            AssemblyRequest::new(["consumer"])
                .allow_start(
                    InstanceSpec::new("consumer", consumer)
                        .bind("dep", BindingTarget::Batch("ghost".into())),
                )
                .allow_start(spec("real", real)),
        )
        .unwrap_err();
    assert_eq!(
        missing_target,
        AssemblyError::TargetNotAllowed {
            instance: "consumer".into(),
            alias: "dep".into(),
            target: BindingTarget::Batch("ghost".into()),
        }
    );
    let unauthorized_existing = k
        .assemble(
            AssemblyRequest::new(["consumer"])
                .allow_start(
                    InstanceSpec::new("consumer", consumer)
                        .bind("dep", BindingTarget::Existing(live_id)),
                )
                .allow_start(spec("real", real)),
        )
        .unwrap_err();
    assert_eq!(
        unauthorized_existing,
        AssemblyError::TargetNotAllowed {
            instance: "consumer".into(),
            alias: "dep".into(),
            target: BindingTarget::Existing(live_id),
        }
    );
    let incompatible = k
        .assemble(
            AssemblyRequest::new(["consumer"])
                .allow_start(
                    InstanceSpec::new("consumer", consumer)
                        .bind("dep", BindingTarget::Batch("newer".into())),
                )
                .allow_start(spec("newer", newer))
                .allow_start(spec("real", real)),
        )
        .unwrap_err();
    assert_eq!(
        incompatible,
        AssemblyError::IncompatibleBinding {
            instance: "consumer".into(),
            alias: "dep".into(),
            target: BindingTarget::Batch("newer".into()),
            capability: Box::new(cap("echo", "1.0.0")),
        }
    );
    assert!(absent(&k, "consumer"));
    assert!(absent(&k, "real"));
    assert!(absent(&k, "newer"));
    assert_eq!(k.snapshot(live_id).unwrap().phase, Phase::Running);
    assert_eq!(call(&mut k, live_id, "log", b"").unwrap(), b"");
}

#[test]
fn undeclared_override_on_an_unselected_candidate_rejects_the_request() {
    let mut k = kernel();
    let bytes = component("");
    let root = k.install(provider_manifest("root"), &bytes).unwrap();
    let spare = k
        .install(consumer_manifest("spare", false), &bytes)
        .unwrap();
    let error = k
        .assemble(
            AssemblyRequest::new(["root"])
                .allow_start(spec("root", root))
                .allow_start(
                    InstanceSpec::new("spare", spare)
                        .bind("ghost", BindingTarget::Batch("root".into())),
                ),
        )
        .unwrap_err();
    assert_eq!(
        error,
        AssemblyError::UndeclaredBinding {
            instance: "spare".into(),
            alias: "ghost".into(),
            target: BindingTarget::Batch("root".into()),
        }
    );
    assert!(k.instances().is_empty());
}

#[test]
fn optional_without_override_does_not_bind_or_start_provider() {
    let mut k = kernel();
    let consumer = k
        .install(consumer_manifest("consumer", true), &component(""))
        .unwrap();
    let failing = component("init-fail");
    let provider = k.install(provider_manifest("provider"), &failing).unwrap();
    let other = k.install(provider_manifest("other"), &failing).unwrap();
    let plan = k
        .assemble(
            AssemblyRequest::new(["consumer"])
                .allow_start(spec("consumer", consumer))
                .allow_start(spec("provider", provider))
                .allow_start(spec("other", other)),
        )
        .unwrap();
    assert_eq!(names(&plan), vec!["consumer"]);
    assert!(plan.starts()[0].bindings.is_empty());
    assert!(plan.reused().is_empty());
    let id = activate_plan(&mut k, plan).unwrap()[0];
    assert_eq!(call(&mut k, id, "resolve-alias", b"dep").unwrap(), b"none");
    assert!(absent(&k, "provider"));
    assert!(absent(&k, "other"));
    let failed = activate(&mut k, vec![spec("provider", provider)]).unwrap_err();
    assert_init_failure(failed, "provider");
    assert_eq!(k.snapshot(id).unwrap().phase, Phase::Running);
    assert_eq!(
        k.instances()
            .into_iter()
            .find(|item| item.name == "provider")
            .unwrap()
            .phase,
        Phase::Ended
    );
    assert!(absent(&k, "other"));
}

#[test]
fn explicit_optional_is_included_and_bad_override_does_not_fall_back() {
    let mut k = kernel();
    let consumer = k
        .install(consumer_manifest("consumer", true), &component("forward"))
        .unwrap();
    let provider = k
        .install(provider_manifest("provider"), &component(""))
        .unwrap();
    let unused = k
        .install(provider_manifest("unused"), &component("init-fail"))
        .unwrap();
    let plan = k
        .assemble(
            AssemblyRequest::new(["consumer"])
                .allow_start(
                    InstanceSpec::new("consumer", consumer)
                        .bind("dep", BindingTarget::Batch("provider".into())),
                )
                .allow_start(spec("provider", provider))
                .allow_start(spec("unused", unused)),
        )
        .unwrap();
    assert_eq!(names(&plan), vec!["consumer", "provider"]);
    assert_eq!(
        plan.initialization_order(),
        ["provider".to_string(), "consumer".to_string()].as_slice()
    );
    assert_eq!(
        bound(&plan, "consumer", "dep"),
        &BindingTarget::Batch("provider".into())
    );
    let ids = activate_plan(&mut k, plan).unwrap();
    assert_eq!(
        call(&mut k, ids[0], "record", b"opt").unwrap(),
        b"provider:1:opt"
    );
    assert_eq!(call(&mut k, ids[1], "log", b"").unwrap(), b"opt\n");
    assert_eq!(
        call(&mut k, ids[1], "count", b"").unwrap(),
        1u32.to_le_bytes()
    );
    assert!(absent(&k, "unused"));
    let rejected = k
        .assemble(
            AssemblyRequest::new(["again"])
                .allow_start(
                    InstanceSpec::new("again", consumer)
                        .bind("dep", BindingTarget::Batch("ghost".into())),
                )
                .allow_start(spec("other", provider)),
        )
        .unwrap_err();
    assert_eq!(
        rejected,
        AssemblyError::TargetNotAllowed {
            instance: "again".into(),
            alias: "dep".into(),
            target: BindingTarget::Batch("ghost".into()),
        }
    );
    assert!(absent(&k, "again"));
    assert!(absent(&k, "other"));
    assert_eq!(call(&mut k, ids[1], "log", b"").unwrap(), b"opt\n");
    let wrong = k
        .install(versioned("wrong", "2.0.0"), &component(""))
        .unwrap();
    let mismatch = k
        .assemble(
            AssemblyRequest::new(["mismatch"])
                .allow_start(
                    InstanceSpec::new("mismatch", consumer)
                        .bind("dep", BindingTarget::Batch("wrong".into())),
                )
                .allow_start(spec("wrong", wrong))
                .allow_start(spec("legal", provider)),
        )
        .unwrap_err();
    assert_eq!(
        mismatch,
        AssemblyError::IncompatibleBinding {
            instance: "mismatch".into(),
            alias: "dep".into(),
            target: BindingTarget::Batch("wrong".into()),
            capability: Box::new(cap("echo", "1.0.0")),
        }
    );
    assert!(absent(&k, "mismatch"));
    assert!(absent(&k, "wrong"));
    assert!(absent(&k, "legal"));
    assert_eq!(call(&mut k, ids[1], "log", b"").unwrap(), b"opt\n");
    assert_eq!(
        call(&mut k, ids[1], "count", b"").unwrap(),
        1u32.to_le_bytes()
    );
}

#[test]
fn automatic_selection_excludes_self_and_explicit_self_bind_is_a_cycle() {
    let mut k = kernel();
    let bytes = component("");
    let self_art = k
        .install(consumer_manifest("selfish", false), &bytes)
        .unwrap();
    let missing = k
        .assemble(AssemblyRequest::new(["selfish"]).allow_start(spec("selfish", self_art)))
        .unwrap_err();
    assert_eq!(
        missing,
        AssemblyError::MissingProvider {
            instance: "selfish".into(),
            alias: "dep".into(),
            capability: Box::new(cap("echo", "1.0.0")),
        }
    );
    let other = k.install(provider_manifest("other"), &bytes).unwrap();
    let forward = k
        .install(consumer_manifest("caller", false), &component("forward"))
        .unwrap();
    let plan = k
        .assemble(
            AssemblyRequest::new(["caller"])
                .allow_start(spec("caller", forward))
                .allow_start(spec("other", other)),
        )
        .unwrap();
    assert_eq!(
        bound(&plan, "caller", "dep"),
        &BindingTarget::Batch("other".into())
    );
    let ids = activate_plan(&mut k, plan).unwrap();
    assert_eq!(
        call(&mut k, ids[0], "record", b"out").unwrap(),
        b"provider:1:out"
    );
    assert_eq!(call(&mut k, ids[1], "log", b"").unwrap(), b"out\n");
    assert_eq!(call(&mut k, ids[0], "log", b"").unwrap(), b"");
    let cycle = k
        .assemble(AssemblyRequest::new(["loop"]).allow_start(
            InstanceSpec::new("loop", self_art).bind("dep", BindingTarget::Batch("loop".into())),
        ))
        .unwrap_err();
    assert_eq!(
        cycle,
        AssemblyError::Kernel(Error::Cycle(vec!["loop".into()]))
    );
    assert!(absent(&k, "loop"));
    assert!(absent(&k, "selfish"));
}

#[test]
fn cycle_reports_blocked_nodes_in_candidate_order() {
    let mut k = kernel();
    let bytes = component("");
    let dependent = k
        .install(consumer_manifest("dependent", false), &bytes)
        .unwrap();
    let independent = k.install(provider_manifest("independent"), &bytes).unwrap();

    let error = k
        .assemble(
            AssemblyRequest::new(["blocked", "independent"])
                .allow_start(
                    spec("blocked", dependent).bind("dep", BindingTarget::Batch("a".into())),
                )
                .allow_start(spec("a", dependent).bind("dep", BindingTarget::Batch("b".into())))
                .allow_start(spec("independent", independent))
                .allow_start(spec("b", dependent).bind("dep", BindingTarget::Batch("a".into()))),
        )
        .unwrap_err();

    assert_eq!(
        error,
        AssemblyError::Kernel(Error::Cycle(vec!["blocked".into(), "a".into(), "b".into()]))
    );
}

#[test]
fn unselected_init_fail_missing_dependency_and_cycle_do_not_affect_planning() {
    let mut k = kernel();
    let bytes = component("");
    let root = k.install(provider_manifest("root"), &bytes).unwrap();
    let needy = k
        .install(consumer_manifest("needy", false), &bytes)
        .unwrap();
    let boom = k
        .install(provider_manifest("boom"), &component("init-fail"))
        .unwrap();
    let xart = k.install(consumer_manifest("x", false), &bytes).unwrap();
    let yart = k.install(consumer_manifest("y", false), &bytes).unwrap();
    let plan = k
        .assemble(
            AssemblyRequest::new(["root"])
                .allow_start(spec("root", root))
                .allow_start(spec("needy", needy))
                .allow_start(spec("boom", boom))
                .allow_start(
                    InstanceSpec::new("x", xart).bind("dep", BindingTarget::Batch("y".into())),
                )
                .allow_start(
                    InstanceSpec::new("y", yart).bind("dep", BindingTarget::Batch("x".into())),
                ),
        )
        .unwrap();
    assert_eq!(names(&plan), vec!["root"]);
    assert_eq!(plan.initialization_order(), ["root".to_string()].as_slice());
    let root_id = activate_plan(&mut k, plan).unwrap()[0];
    assert_eq!(k.snapshot(root_id).unwrap().phase, Phase::Running);
    for name in ["needy", "boom", "x", "y"] {
        assert!(absent(&k, name), "{name}");
    }
    let init_error = activate(&mut k, vec![spec("boom", boom)]).unwrap_err();
    assert_init_failure(init_error, "boom");
    let before = k.instances().len();
    let cycle = activate(
        &mut k,
        vec![
            InstanceSpec::new("x", xart).bind("dep", BindingTarget::Batch("y".into())),
            InstanceSpec::new("y", yart).bind("dep", BindingTarget::Batch("x".into())),
        ],
    )
    .unwrap_err();
    assert!(matches!(cycle, Error::Cycle(_)), "{cycle:?}");
    assert_eq!(k.instances().len(), before);
    assert_eq!(k.snapshot(root_id).unwrap().phase, Phase::Running);
    assert_eq!(
        call(&mut k, root_id, "count", b"").unwrap(),
        0u32.to_le_bytes()
    );
}

#[test]
fn assemble_does_not_run_init_or_reserve_a_name() {
    let mut k = kernel();
    let boom = k
        .install(provider_manifest("boom"), &component("init-fail"))
        .unwrap();
    let side = k
        .install(provider_manifest("side"), &component(""))
        .unwrap();
    let plan = k
        .assemble(AssemblyRequest::new(["boom"]).allow_start(spec("boom", boom)))
        .unwrap();
    assert_eq!(names(&plan), vec!["boom"]);
    assert!(
        k.instances().is_empty(),
        "assemble must not create instances"
    );
    let side_id = activate(&mut k, vec![spec("side", side)]).unwrap()[0];
    assert_eq!(
        call(&mut k, side_id, "record", b"alive").unwrap(),
        b"provider:1:alive"
    );
    assert!(absent(&k, "boom"));
    let error = activate_plan(&mut k, plan).unwrap_err();
    assert_init_failure(error, "boom");
    assert_eq!(k.snapshot(side_id).unwrap().phase, Phase::Running);
    assert_eq!(call(&mut k, side_id, "log", b"").unwrap(), b"alive\n");
    assert_eq!(
        k.instances()
            .into_iter()
            .find(|item| item.name == "boom")
            .unwrap()
            .phase,
        Phase::Ended
    );
}

#[test]
fn stopped_provider_fails_the_frozen_plan_without_reselection() {
    let mut k = kernel();
    let bytes = component("");
    let first = k.install(provider_manifest("first"), &bytes).unwrap();
    let second = k.install(provider_manifest("second"), &bytes).unwrap();
    let alternate = k.install(provider_manifest("alternate"), &bytes).unwrap();
    let consumer = k
        .install(consumer_manifest("consumer", false), &component("forward"))
        .unwrap();
    let first_id = activate(&mut k, vec![spec("first", first)]).unwrap()[0];
    let second_id = activate(&mut k, vec![spec("second", second)]).unwrap()[0];
    assert_eq!(
        call(&mut k, first_id, "record", b"f").unwrap(),
        b"provider:1:f"
    );
    assert_eq!(
        call(&mut k, second_id, "record", b"s").unwrap(),
        b"provider:1:s"
    );
    let plan = k
        .assemble(
            AssemblyRequest::new(["consumer"])
                .allow_start(
                    InstanceSpec::new("consumer", consumer)
                        .bind("dep", BindingTarget::Existing(first_id)),
                )
                .allow_existing(first_id)
                .allow_existing(second_id)
                .allow_start(spec("alternate", alternate)),
        )
        .unwrap();
    assert_eq!(plan.reused(), &[first_id]);
    assert_eq!(names(&plan), vec!["consumer"]);
    stop(&mut k, first_id).unwrap();
    let error = activate_plan(&mut k, plan).unwrap_err();
    assert_eq!(error, Error::Revoked);
    assert_eq!(k.snapshot(first_id).unwrap().phase, Phase::Ended);
    assert_eq!(k.snapshot(second_id).unwrap().phase, Phase::Running);
    assert_eq!(call(&mut k, second_id, "log", b"").unwrap(), b"s\n");
    assert_eq!(
        call(&mut k, second_id, "count", b"").unwrap(),
        1u32.to_le_bytes()
    );
    assert!(absent(&k, "consumer"));
    assert!(absent(&k, "alternate"));
}

#[test]
fn occupied_name_fails_the_frozen_plan_without_reselection() {
    let mut k = kernel();
    let bytes = component("");
    let taken = k.install(provider_manifest("taken"), &bytes).unwrap();
    let alternate = k.install(provider_manifest("alternate"), &bytes).unwrap();
    let occupant_art = k.install(provider_manifest("occupant"), &bytes).unwrap();
    let plan = k
        .assemble(
            AssemblyRequest::new(["taken"])
                .allow_start(spec("taken", taken))
                .allow_start(spec("alternate", alternate)),
        )
        .unwrap();
    assert_eq!(names(&plan), vec!["taken"]);
    let occupant = activate(&mut k, vec![spec("taken", occupant_art)]).unwrap()[0];
    assert_eq!(
        call(&mut k, occupant, "record", b"mine").unwrap(),
        b"provider:1:mine"
    );
    let error = activate_plan(&mut k, plan).unwrap_err();
    assert_eq!(error, Error::DuplicateInstance("taken".into()));
    assert_eq!(k.snapshot(occupant).unwrap().phase, Phase::Running);
    assert_eq!(call(&mut k, occupant, "log", b"").unwrap(), b"mine\n");
    assert_eq!(
        call(&mut k, occupant, "count", b"").unwrap(),
        1u32.to_le_bytes()
    );
    assert!(absent(&k, "alternate"));
    assert_eq!(
        k.instances()
            .iter()
            .filter(|item| item.name == "taken")
            .count(),
        1
    );
}

#[test]
fn assembled_batch_rollback_preserves_the_old_provider() {
    let mut k = kernel();
    let shared = k
        .install(provider_manifest("shared"), &component(""))
        .unwrap();
    let bridge = k
        .install(
            consumer_manifest("bridge", false),
            &component("forward,cleanup-b"),
        )
        .unwrap();
    let failing = k
        .install(
            consumer_manifest("failing", false),
            &component("init-fail,cleanup-a"),
        )
        .unwrap();
    let shared_id = activate(&mut k, vec![spec("shared", shared)]).unwrap()[0];
    assert_eq!(
        call(&mut k, shared_id, "record", b"keep").unwrap(),
        b"provider:1:keep"
    );
    let plan = k
        .assemble(
            AssemblyRequest::new(["failing"])
                .allow_start(
                    InstanceSpec::new("failing", failing)
                        .bind("dep", BindingTarget::Batch("bridge".into())),
                )
                .allow_start(
                    InstanceSpec::new("bridge", bridge)
                        .bind("dep", BindingTarget::Existing(shared_id)),
                )
                .allow_existing(shared_id),
        )
        .unwrap();
    assert_eq!(names(&plan), vec!["failing", "bridge"]);
    assert_eq!(plan.reused(), &[shared_id]);
    assert_eq!(
        plan.initialization_order(),
        ["bridge".to_string(), "failing".to_string()].as_slice()
    );
    let error = activate_plan(&mut k, plan).unwrap_err();
    assert_init_failure(error, "failing");
    assert_eq!(k.snapshot(shared_id).unwrap().phase, Phase::Running);
    assert_eq!(
        call(&mut k, shared_id, "log", b"").unwrap(),
        b"keep\nA\nB\n"
    );
    assert_eq!(
        call(&mut k, shared_id, "count", b"").unwrap(),
        3u32.to_le_bytes()
    );
    for name in ["failing", "bridge"] {
        let snap = k
            .instances()
            .into_iter()
            .find(|item| item.name == name)
            .unwrap();
        assert_eq!(snap.phase, Phase::Ended, "{name}");
    }
    assert_eq!(
        call(&mut k, shared_id, "record", b"after").unwrap(),
        b"provider:4:after"
    );
}

#[test]
fn manifest_queries_return_clones_and_leave_authority_unchanged() {
    let mut k = kernel();
    let mut other = kernel();
    let original = provider_manifest("kept");
    let artifact = k.install(original.clone(), &component("")).unwrap();
    let foreign_art = other.install(original.clone(), &component("")).unwrap();
    let mut queried = k.artifact_manifest(artifact).unwrap();
    assert_eq!(queried, original);
    queried.id = "mutated".into();
    queried.provides.clear();
    assert_eq!(k.artifact_manifest(artifact).unwrap(), original);
    assert_eq!(
        k.artifact_manifest(foreign_art).unwrap_err(),
        Error::UnknownArtifact
    );
    let id = activate(&mut k, vec![spec("kept", artifact)]).unwrap()[0];
    let mut instance = k.instance_manifest(id).unwrap();
    assert_eq!(instance, original);
    instance.version = semver::Version::new(9, 9, 9);
    assert_eq!(k.instance_manifest(id).unwrap(), original);
    let foreign_id = activate(&mut other, vec![spec("kept", foreign_art)]).unwrap()[0];
    assert_eq!(
        k.instance_manifest(foreign_id).unwrap_err(),
        Error::UnknownInstance
    );
    stop(&mut k, id).unwrap();
    assert_eq!(k.snapshot(id).unwrap().phase, Phase::Ended);
    assert_eq!(k.instance_manifest(id).unwrap(), original);
    assert_eq!(k.artifact_manifest(artifact).unwrap(), original);
}

#[test]
fn roots_must_be_nonempty_unique_new_instances() {
    let mut k = kernel();
    let artifact = k.install(provider_manifest("a"), &component("")).unwrap();
    assert_eq!(
        k.assemble(AssemblyRequest::new(Vec::<&str>::new()))
            .unwrap_err(),
        AssemblyError::EmptyRoots
    );
    assert_eq!(
        k.assemble(AssemblyRequest::new(Vec::<&str>::new()).allow_start(spec("a", artifact)))
            .unwrap_err(),
        AssemblyError::EmptyRoots
    );
    assert_eq!(
        k.assemble(AssemblyRequest::new(["a", "a"]).allow_start(spec("a", artifact)))
            .unwrap_err(),
        AssemblyError::DuplicateRoot("a".into())
    );
    assert_eq!(
        k.assemble(AssemblyRequest::new(["missing"]).allow_start(spec("a", artifact)))
            .unwrap_err(),
        AssemblyError::RootNotAllowed("missing".into())
    );
    let live = activate(&mut k, vec![spec("live", artifact)]).unwrap()[0];
    assert_eq!(
        k.assemble(AssemblyRequest::new(["live"]).allow_existing(live))
            .unwrap_err(),
        AssemblyError::RootNotAllowed("live".into())
    );
    assert_eq!(k.snapshot(live).unwrap().phase, Phase::Running);
    assert!(absent(&k, "a"));
}

#[test]
fn reused_ids_are_deduped_and_only_referenced_providers_are_listed() {
    let mut k = kernel();
    let bytes = component("");
    let a = k.install(provider_manifest("a"), &bytes).unwrap();
    let b = k.install(provider_manifest("b"), &bytes).unwrap();
    let c = k.install(provider_manifest("c"), &bytes).unwrap();
    let dual = k.install(dual_manifest(), &bytes).unwrap();
    let a_id = activate(&mut k, vec![spec("a", a)]).unwrap()[0];
    let b_id = activate(&mut k, vec![spec("b", b)]).unwrap()[0];
    let c_id = activate(&mut k, vec![spec("c", c)]).unwrap()[0];
    let plan = k
        .assemble(
            AssemblyRequest::new(["dual"])
                .allow_start(
                    InstanceSpec::new("dual", dual)
                        .bind("dep", BindingTarget::Existing(a_id))
                        .bind("other", BindingTarget::Existing(b_id)),
                )
                .allow_existing(a_id)
                .allow_existing(a_id)
                .allow_existing(b_id)
                .allow_existing(c_id),
        )
        .unwrap();
    let mut expected = [a_id, b_id];
    expected.sort();
    assert_eq!(plan.reused(), expected.as_slice());
    assert!(!plan.reused().contains(&c_id));
    assert_eq!(names(&plan), vec!["dual"]);
    let id = activate_plan(&mut k, plan).unwrap()[0];
    assert_eq!(
        call(&mut k, id, "resolve-alias", b"dep").unwrap(),
        b"provider:1:via-resolve"
    );
    assert_eq!(
        call(&mut k, id, "resolve-alias", b"other").unwrap(),
        b"provider:1:via-resolve"
    );
    assert_eq!(call(&mut k, a_id, "log", b"").unwrap(), b"via-resolve\n");
    assert_eq!(call(&mut k, b_id, "log", b"").unwrap(), b"via-resolve\n");
    assert_eq!(call(&mut k, c_id, "log", b"").unwrap(), b"");
    assert_eq!(
        call(&mut k, c_id, "count", b"").unwrap(),
        0u32.to_le_bytes()
    );
}

#[test]
fn exact_version_does_not_select_a_newer_provider() {
    let mut k = kernel();
    let newer = k
        .install(versioned("newer", "2.0.0"), &component("init-fail"))
        .unwrap();
    let consumer = k
        .install(consumer_manifest("consumer", false), &component("forward"))
        .unwrap();
    let missing = k
        .assemble(
            AssemblyRequest::new(["consumer"])
                .allow_start(spec("consumer", consumer))
                .allow_start(spec("newer", newer)),
        )
        .unwrap_err();
    assert_eq!(
        missing,
        AssemblyError::MissingProvider {
            instance: "consumer".into(),
            alias: "dep".into(),
            capability: Box::new(cap("echo", "1.0.0")),
        }
    );
    let current = k
        .install(versioned("current", "1.0.0"), &component(""))
        .unwrap();
    let plan = k
        .assemble(
            AssemblyRequest::new(["consumer"])
                .allow_start(spec("consumer", consumer))
                .allow_start(spec("newer", newer))
                .allow_start(spec("current", current)),
        )
        .unwrap();
    assert_eq!(names(&plan), vec!["consumer", "current"]);
    assert_eq!(
        bound(&plan, "consumer", "dep"),
        &BindingTarget::Batch("current".into())
    );
    let ids = activate_plan(&mut k, plan).unwrap();
    assert_eq!(
        call(&mut k, ids[0], "record", b"exact").unwrap(),
        b"provider:1:exact"
    );
    assert_eq!(call(&mut k, ids[1], "log", b"").unwrap(), b"exact\n");
    assert!(absent(&k, "newer"));
    let failed = activate(&mut k, vec![spec("newer", newer)]).unwrap_err();
    assert_init_failure(failed, "newer");
    assert_eq!(call(&mut k, ids[1], "log", b"").unwrap(), b"exact\n");
    assert_eq!(k.snapshot(ids[0]).unwrap().phase, Phase::Running);
}

#[test]
fn assemble_counts_selected_instances_and_activate_rechecks_remaining_quota() {
    let mut k = Kernel::new(Limits {
        max_instances: 2,
        ..Limits::default()
    })
    .unwrap();
    let bytes = component("");
    let root = k.install(consumer_manifest("root", false), &bytes).unwrap();
    let provider = k.install(provider_manifest("provider"), &bytes).unwrap();
    let spare = k.install(provider_manifest("spare"), &bytes).unwrap();
    let extra = k.install(provider_manifest("extra"), &bytes).unwrap();
    let plan = k
        .assemble(
            AssemblyRequest::new(["root"])
                .allow_start(
                    InstanceSpec::new("root", root)
                        .bind("dep", BindingTarget::Batch("provider".into())),
                )
                .allow_start(spec("provider", provider))
                .allow_start(spec("spare", spare))
                .allow_start(spec("extra", extra)),
        )
        .unwrap();
    assert_eq!(names(&plan), vec!["root", "provider"]);
    assert_eq!(
        bound(&plan, "root", "dep"),
        &BindingTarget::Batch("provider".into())
    );
    assert!(plan.reused().is_empty());
    assert!(k.instances().is_empty());
    let placeholder = activate(&mut k, vec![spec("placeholder", spare)]).unwrap()[0];
    assert_eq!(
        call(&mut k, placeholder, "record", b"hold").unwrap(),
        b"provider:1:hold"
    );
    assert_eq!(
        activate_plan(&mut k, plan).unwrap_err(),
        Error::ResourceLimit("instances".into())
    );
    for name in ["root", "provider", "spare", "extra"] {
        assert!(absent(&k, name), "{name}");
    }
    assert_eq!(k.snapshot(placeholder).unwrap().phase, Phase::Running);
    assert_eq!(call(&mut k, placeholder, "log", b"").unwrap(), b"hold\n");
    assert_eq!(
        call(&mut k, placeholder, "count", b"").unwrap(),
        1u32.to_le_bytes()
    );
    assert_eq!(
        k.instances()
            .iter()
            .filter(|item| item.phase != Phase::Ended)
            .count(),
        1
    );
}

#[test]
fn consumer_init_records_on_batch_ready_provider() {
    let mut k = kernel();
    let provider = k
        .install(provider_manifest("provider"), &component(""))
        .unwrap();
    let consumer = k
        .install(
            consumer_manifest("consumer", false),
            &component("init-record"),
        )
        .unwrap();
    let plan = k
        .assemble(
            AssemblyRequest::new(["consumer"])
                .allow_start(spec("consumer", consumer))
                .allow_start(spec("provider", provider)),
        )
        .unwrap();
    assert_eq!(names(&plan), vec!["consumer", "provider"]);
    assert_eq!(
        plan.initialization_order(),
        ["provider".to_string(), "consumer".to_string()].as_slice()
    );
    let ids = activate_plan(&mut k, plan).unwrap();
    assert_eq!(k.snapshot(ids[0]).unwrap().name, "consumer");
    assert_eq!(k.snapshot(ids[1]).unwrap().name, "provider");
    assert_eq!(k.snapshot(ids[0]).unwrap().phase, Phase::Running);
    assert_eq!(k.snapshot(ids[1]).unwrap().phase, Phase::Running);
    assert_eq!(call(&mut k, ids[1], "log", b"").unwrap(), b"init\n");
    assert_eq!(
        call(&mut k, ids[1], "count", b"").unwrap(),
        1u32.to_le_bytes()
    );
    assert_eq!(call(&mut k, ids[0], "log", b"").unwrap(), b"");
}

#[test]
fn frozen_plan_with_implicit_dependency_is_scoped_to_its_original_kernel() {
    let mut owner = kernel();
    let provider = owner.install(provider_manifest("provider"), &component("")).unwrap();
    let consumer = owner.install(consumer_manifest("consumer", false), &component("forward")).unwrap();
    let plan = owner.assemble(
        AssemblyRequest::new(["consumer"])
            .allow_start(spec("consumer", consumer))
            .allow_start(spec("provider", provider)),
    ).unwrap();
    assert_eq!(names(&plan), ["consumer", "provider"]);
    let mut other = kernel();
    assert!(matches!(
        other.prepare_activation(plan),
        Err(ManagementError::Assembly(AssemblyError::ForeignKernel))
    ));
    assert!(owner.instances().is_empty());
    assert!(other.instances().is_empty());
}

#[test]
fn queued_activation_revalidates_a_previously_running_provider() {
    let mut k = kernel();
    let provider = k.install(provider_manifest("provider"), &component("")).unwrap();
    let provider_id = activate(&mut k, vec![spec("provider", provider)]).unwrap()[0];
    let consumer = k.install(consumer_manifest("consumer", false), &component("forward")).unwrap();
    let plan = k.assemble(
        AssemblyRequest::new(["consumer"])
            .allow_start(spec("consumer", consumer))
            .allow_existing(provider_id),
    ).unwrap();
    // Stop is queued, not yet executed: synchronous preparation sees a valid graph.
    let stopping = k.stop(provider_id).unwrap();
    let activation = k.prepare_activation(plan).unwrap();
    assert_eq!(k.snapshot(provider_id).unwrap().phase, Phase::Running);
    let (_, stopped, activated) = futures::executor::block_on(async {
        futures::join!(k.drive(), stopping.wait(), activation.wait())
    });
    assert!(stopped.is_ok());
    assert_eq!(activated.unwrap_err(), Error::Revoked);
    assert!(absent(&k, "consumer"));
}
