mod support;

use std::{fs, path::PathBuf};

use futures::executor::block_on;
use ostler::{
    AssemblyError, AssemblyPlan, AssemblyRequest, BehaviorPolicy, BindingReason, BindingTarget, CancelResult,
    CollectionError, CollectionLimits, Error, InstanceCandidate, Kernel, Limits, ManagementError,
    Manifest, PackageId, PackageRef, PluginCollection, ProviderChoice, build_collection_index,
};

struct Deployment(PathBuf);

impl Deployment {
    fn new(name: &str) -> Self {
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("collection-{name}-{}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn package(&self, directory: &str, manifest: &Manifest, component: &[u8]) {
        let path = self.0.join(directory);
        fs::create_dir_all(&path).unwrap();
        let text = toml::to_string(manifest).unwrap();
        let component = support::component_with_manifest(component, &text);
        fs::write(path.join("plugin.toml"), text).unwrap();
        fs::write(path.join("plugin.wasm"), component).unwrap();
    }

    fn publish(&self, directories: &[&str]) -> PluginCollection {
        let index = build_collection_index(
            &self.0,
            directories.iter().copied(),
            &CollectionLimits::default(),
        )
        .unwrap();
        fs::write(self.0.join("plugins.toml"), index).unwrap();
        PluginCollection::read(self.0.join("plugins.toml"), &CollectionLimits::default()).unwrap()
    }
}

impl Drop for Deployment {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn identity(name: &str) -> PackageId {
    PackageId {
        id: name.into(),
        version: "1.0.0".parse().unwrap(),
    }
}

fn execute(kernel: &mut Kernel, request: AssemblyRequest) -> ostler::EnabledPlugins {
    let plan = kernel.assemble(request).unwrap();
    let operation = kernel.prepare_activation(plan).unwrap();
    block_on(support::wait(kernel, operation)).unwrap()
}

fn loading_failure(error: ManagementError) -> ostler::PackageLoadReport {
    match error {
        ManagementError::PackageLoadingFailed(report) => *report,
        other => panic!("expected a package loading report: {other:?}"),
    }
}

#[test]
fn selected_packages_share_code_not_state_and_use_the_frozen_index() {
    let deployment = Deployment::new("selected");
    deployment.package(
        "counter",
        &support::provider_manifest("counter"),
        &support::component(""),
    );
    deployment.package(
        "report",
        &support::consumer_manifest("report", false),
        &support::component("forward"),
    );
    let mut unused = support::provider_manifest("unused");
    unused.provides.clear();
    deployment.package("unused", &unused, &support::component(""));
    let collection = deployment.publish(&["counter", "report", "unused"]);
    let counter = collection.package(&identity("counter")).unwrap();
    let report = collection.package(&identity("report")).unwrap();
    let unused = collection.package(&identity("unused")).unwrap();
    for directory in ["counter", "report", "unused"] {
        fs::remove_file(deployment.0.join(directory).join("plugin.toml")).unwrap();
    }
    fs::remove_file(deployment.0.join("unused/plugin.wasm")).unwrap();
    fs::write(deployment.0.join("plugins.toml"), "invalid replacement").unwrap();

    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let request = AssemblyRequest::new(["report", "counter-b"])
        .allow_start(
            InstanceCandidate::new("report", report)
                .bind("dep", BindingTarget::Batch("counter-a".into())),
        )
        .allow_start(InstanceCandidate::new("counter-a", counter.clone()))
        .allow_start(InstanceCandidate::new("counter-b", counter))
        .allow_start(InstanceCandidate::new("unused", unused));
    let plan = kernel.assemble(request).unwrap();
    assert!(kernel.packages().is_empty());
    assert!(kernel.instances().is_empty());
    assert_eq!(
        plan.initialization_order(),
        ["counter-a", "report", "counter-b"]
    );
    let operation = kernel.prepare_activation(plan).unwrap();
    assert_eq!(kernel.packages().len(), 2);
    assert!(kernel.instances().is_empty());
    let enabled = block_on(support::wait(&mut kernel, operation)).unwrap();
    assert_eq!(
        support::call(
            &mut kernel,
            enabled.instance("report").unwrap(),
            "record",
            b"one"
        )
        .unwrap(),
        b"provider:1:one"
    );
    assert_eq!(
        support::call(
            &mut kernel,
            enabled.instance("counter-b").unwrap(),
            "record",
            b"two"
        )
        .unwrap(),
        b"provider:1:two"
    );
    assert_eq!(
        support::call(
            &mut kernel,
            enabled.instance("counter-a").unwrap(),
            "count",
            b""
        )
        .unwrap(),
        1u32.to_le_bytes()
    );
    assert!(enabled.instance("unused").is_none());
    assert!(block_on(kernel.stop_batch(&enabled)).is_success());
}

#[test]
fn failed_selected_content_reports_prepared_artifacts_without_starting_instances() {
    let deployment = Deployment::new("partial");
    for name in ["first", "broken"] {
        deployment.package(
            name,
            &support::provider_manifest(name),
            &support::component(""),
        );
    }
    let collection = deployment.publish(&["first", "broken"]);
    fs::write(
        deployment.0.join("broken/plugin.wasm"),
        b"not the published component",
    )
    .unwrap();
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let request = AssemblyRequest::new(["first", "broken"])
        .allow_start(InstanceCandidate::new(
            "first",
            collection.package(&identity("first")).unwrap(),
        ))
        .allow_start(InstanceCandidate::new(
            "broken",
            collection.package(&identity("broken")).unwrap(),
        ));
    let plan = kernel.assemble(request).unwrap();
    let report = loading_failure(kernel.prepare_activation(plan).unwrap_err());
    assert_eq!(report.registered.len(), 1);
    assert_eq!(report.registered[0].identity(), identity("first"));
    assert_eq!(report.failures.len(), 1);
    assert_eq!(report.failures[0].directory, deployment.0.join("broken"));
    assert!(
        matches!(&report.failures[0].error, ManagementError::Collection(CollectionError::DigestMismatch(path)) if path == &deployment.0.join("broken/plugin.wasm"))
    );
    assert!(kernel.package(&identity("first")).is_some());
    assert!(kernel.package(&identity("broken")).is_none());
    assert!(kernel.instances().is_empty());
    block_on(kernel.drive());
    assert!(kernel.instances().is_empty());
}

#[test]
fn cancellation_does_not_undo_synchronous_preparation() {
    let deployment = Deployment::new("cancel");
    deployment.package(
        "counter",
        &support::provider_manifest("counter"),
        &support::component(""),
    );
    let collection = deployment.publish(&["counter"]);
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let plan = kernel
        .assemble(
            AssemblyRequest::new(["counter"]).allow_start(InstanceCandidate::new(
                "counter",
                collection.package(&identity("counter")).unwrap(),
            )),
        )
        .unwrap();
    let operation = kernel.prepare_activation(plan).unwrap();
    assert_eq!(operation.cancel(), CancelResult::QueuedCancelled);
    assert!(kernel.package(&identity("counter")).is_some());
    assert!(kernel.instances().is_empty());
    assert!(matches!(
        block_on(support::wait(&mut kernel, operation)),
        Err(Error::Cancelled)
    ));
    assert!(kernel.instances().is_empty());
}

fn is_denied(error: &ManagementError) -> bool {
    match error {
        ManagementError::Kernel(Error::BehaviorDenied { .. }) => true,
        ManagementError::Assembly(AssemblyError::Kernel(Error::BehaviorDenied { .. })) => true,
        ManagementError::PackageLoadingFailed(report) => report
            .failures
            .iter()
            .any(|failure| is_denied(&failure.error)),
        ManagementError::PreparationFailed { cause, .. } => is_denied(cause),
        _ => false,
    }
}

#[test]
fn matching_cached_content_does_not_authorize_another_source() {
    let deployment = Deployment::new("authorization");
    let manifest = support::provider_manifest("counter");
    let component = support::component("");
    for directory in ["allowed", "denied"] {
        deployment.package(directory, &manifest, &component);
    }
    let allowed = deployment.publish(&["allowed"]);
    let denied = deployment.publish(&["denied"]);
    let policy = BehaviorPolicy::default().allow_package_directory(deployment.0.join("allowed"));
    let mut kernel = Kernel::with_policy(Limits::default(), policy).unwrap();
    let enabled = execute(
        &mut kernel,
        AssemblyRequest::new(["first"]).allow_start(InstanceCandidate::new(
            "first",
            allowed.package(&identity("counter")).unwrap(),
        )),
    );
    assert!(block_on(kernel.stop_batch(&enabled)).is_success());
    let plan_or_error = kernel.assemble(AssemblyRequest::new(["second"]).allow_start(
        InstanceCandidate::new("second", denied.package(&identity("counter")).unwrap()),
    ));
    let error = match plan_or_error {
        Ok(plan) => kernel.prepare_activation(plan).unwrap_err(),
        Err(error) => ManagementError::Assembly(error),
    };
    assert!(
        is_denied(&error),
        "source authorization was lost: {error:?}"
    );
    assert!(
        !kernel
            .instances()
            .iter()
            .any(|instance| instance.name == "second")
    );
}

#[test]
fn new_directory_must_match_index_before_reusing_verified_artifact() {
    let deployment = Deployment::new("reuse");
    let manifest = support::provider_manifest("counter");
    let component = support::component("");
    for directory in ["first", "second"] {
        deployment.package(directory, &manifest, &component);
    }
    let first = deployment.publish(&["first"]);
    let second = deployment.publish(&["second"]);
    let mut kernel = Kernel::new(Limits {
        max_artifacts: 1,
        ..Limits::default()
    })
    .unwrap();
    let id = identity("counter");
    let first_dir = deployment.0.join("first");
    let second_dir = deployment.0.join("second");
    let enabled = execute(
        &mut kernel,
        AssemblyRequest::new(["first"]).allow_start(InstanceCandidate::new(
            "first",
            first.package(&id).unwrap(),
        )),
    );
    assert!(block_on(kernel.stop_batch(&enabled)).is_success());
    let artifact = kernel.package(&id).unwrap().artifact();

    let request_second = || {
        AssemblyRequest::new(["second"])
            .allow_start(InstanceCandidate::new("second", second.package(&id).unwrap()))
    };
    let frozen = kernel.assemble(request_second()).unwrap();
    let path = second_dir.join("plugin.wasm");
    let original = fs::read(&path).unwrap();
    fs::write(&path, b"not the indexed component").unwrap();
    let report = loading_failure(kernel.prepare_activation(frozen).unwrap_err());
    let [failure] = report.failures.as_slice() else {
        panic!("expected one failed source, got {report:?}");
    };
    assert_eq!(failure.directory, second_dir);
    assert!(matches!(
        &failure.error,
        ManagementError::Collection(CollectionError::DigestMismatch(actual)) if actual == &path
    ));
    assert_eq!(kernel.package_sources(&id), std::slice::from_ref(&first_dir));
    block_on(kernel.drive());
    assert!(
        kernel
            .instances()
            .iter()
            .all(|instance| instance.name != "second")
    );

    fs::write(&path, original).unwrap();
    let enabled = execute(&mut kernel, request_second());
    assert_eq!(
        support::call(
            &mut kernel,
            enabled.instance("second").unwrap(),
            "record",
            b"second"
        )
        .unwrap(),
        b"provider:1:second"
    );
    assert!(block_on(kernel.stop_batch(&enabled)).is_success());
    let registered = kernel.package(&id).unwrap();
    assert_eq!(registered.artifact(), artifact);
    assert_eq!(registered.directories(), [first_dir, second_dir]);

    // Once verified, the same source stays a compiled snapshot, not a live
    // file binding. The removal must not turn that snapshot into a cache miss.
    fs::remove_file(path).unwrap();
    let enabled = execute(&mut kernel, request_second());
    assert!(block_on(kernel.stop_batch(&enabled)).is_success());
}

#[test]
fn saved_choices_reuse_exact_indexed_candidates_without_bypassing_policy() {
    let deployment = Deployment::new("remembered-providers");
    let echo_consumer = support::consumer_manifest("echo-consumer", false);
    let mut other_consumer = support::consumer_manifest("other-consumer", false);
    other_consumer.provides.clear();
    other_consumer.dependencies.get_mut("dep").unwrap().id = "other".into();
    let echo = support::provider_manifest("echo");
    let mut other = support::provider_manifest("other");
    let capability = other.provides.remove("echo").unwrap();
    other.provides.insert("other".into(), capability);
    let bytes = support::component("");
    for (path, manifest) in [
        ("echo-consumer", &echo_consumer),
        ("other-consumer", &other_consumer),
        ("echo", &echo),
        ("other", &other),
    ] {
        deployment.package(path, manifest, &bytes);
    }
    let original = deployment.publish(&["echo-consumer", "other-consumer", "echo", "other"]);
    deployment.package("changed", &echo, &support::component("forward"));
    let changed = deployment.publish(&["changed"]);

    let request = |roots: &[&str], echo_b: &PluginCollection, pin_echo: bool| {
        let mut consumer_a = InstanceCandidate::new(
            "consumer-a",
            original.package(&identity("echo-consumer")).unwrap(),
        );
        if pin_echo {
            consumer_a = consumer_a.bind("dep", BindingTarget::Batch("echo-a".into()));
        }
        let mut request = AssemblyRequest::new(roots.iter().copied()).allow_start(consumer_a);
        for (name, package, collection) in [
            ("consumer-b", "other-consumer", &original),
            ("echo-a", "echo", &original),
            ("echo-b", "echo", echo_b),
            ("other-a", "other", &original),
            ("other-b", "other", &original),
        ] {
            request = request.allow_start(InstanceCandidate::new(
                name,
                collection.package(&identity(package)).unwrap(),
            ));
        }
        request
    };
    let roots = ["consumer-b", "consumer-a"];
    let host = Kernel::new(Limits::default()).unwrap();
    let AssemblyError::AmbiguousProviders(questions) =
        host.assemble(request(&roots, &original, false)).unwrap_err()
    else {
        panic!("expected both provider questions");
    };
    let [echo, other] = questions.as_slice() else { panic!("expected two questions") };
    assert_eq!(echo.instance, "consumer-a");
    assert_eq!(other.instance, "consumer-b");
    let answers = [echo.choose("echo-b").unwrap(), other.choose("other-b").unwrap()];
    let restored = answers.map(|answer| {
        let (key, provider) = answer.persistent_parts().unwrap();
        ProviderChoice::from_persistent(key, provider)
    });
    let check_binding = |plan: &AssemblyPlan, instance: &str, target: &str, reason: BindingReason| {
        let spec = plan.starts().iter().find(|item| item.name == instance).unwrap();
        let binding = &spec.bindings["dep"];
        assert_eq!(binding.target, BindingTarget::Batch(target.into()));
        assert_eq!(binding.reason, reason);
    };
    let fresh = Kernel::new(Limits::default()).unwrap();
    let plan = fresh
        .assemble(request(&roots, &original, false).with_provider_choices(restored.clone()))
        .unwrap();
    check_binding(&plan, "consumer-a", "echo-b", BindingReason::ProviderChoice);
    check_binding(&plan, "consumer-b", "other-b", BindingReason::ProviderChoice);

    let pinned = fresh
        .assemble(request(&roots, &original, true).with_provider_choices(restored.clone()))
        .unwrap();
    check_binding(&pinned, "consumer-a", "echo-a", BindingReason::ExplicitBinding);
    check_binding(&pinned, "consumer-b", "other-b", BindingReason::ProviderChoice);

    let AssemblyError::AmbiguousProviders(questions) = fresh
        .assemble(request(&roots, &changed, false).with_provider_choices(restored.clone()))
        .unwrap_err()
    else {
        panic!("a changed component must invalidate its old choice");
    };
    let [question] = questions.as_slice() else { panic!("only echo-b changed") };
    assert_eq!(question.instance, "consumer-a");

    let restricted = Kernel::with_policy(
        Limits::default(),
        BehaviorPolicy::default().allow_package_loading(),
    )
    .unwrap();
    let allowed_roots = ["consumer-b", "consumer-a", "echo-a", "other-a", "other-b"];
    let plan = restricted
        .assemble(request(&allowed_roots, &original, false).with_provider_choices(restored))
        .unwrap();
    check_binding(&plan, "consumer-a", "echo-a", BindingReason::OnlyEligible);
    check_binding(&plan, "consumer-b", "other-b", BindingReason::ProviderChoice);
    assert!(plan.starts().iter().all(|spec| spec.name != "echo-b"));
}

#[test]
fn same_package_version_with_different_content_is_not_a_cache_hit() {
    let deployment = Deployment::new("conflict");
    let manifest = support::provider_manifest("counter");
    deployment.package("first", &manifest, &support::component(""));
    deployment.package("different", &manifest, &support::component("forward"));
    let first = deployment.publish(&["first"]);
    let different = deployment.publish(&["different"]);
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let enabled = execute(
        &mut kernel,
        AssemblyRequest::new(["first"]).allow_start(InstanceCandidate::new(
            "first",
            first.package(&identity("counter")).unwrap(),
        )),
    );
    assert!(block_on(kernel.stop_batch(&enabled)).is_success());
    let artifact = kernel.package(&identity("counter")).unwrap().artifact();
    let plan = kernel
        .assemble(
            AssemblyRequest::new(["different"]).allow_start(InstanceCandidate::new(
                "different",
                different.package(&identity("counter")).unwrap(),
            )),
        )
        .unwrap();
    let report = loading_failure(kernel.prepare_activation(plan).unwrap_err());
    assert!(
        matches!(&report.failures[0].error, ManagementError::PackageContentConflict { package } if package == &identity("counter"))
    );
    assert_eq!(
        kernel.package(&identity("counter")).unwrap().artifact(),
        artifact
    );
}

#[test]
fn embedded_metadata_must_match_even_when_index_digest_matches() {
    let deployment = Deployment::new("metadata");
    deployment.package(
        "counter",
        &support::provider_manifest("counter"),
        &support::component(""),
    );
    let collection = deployment.publish(&["counter"]);
    let mut index: toml::Value =
        toml::from_str(&fs::read_to_string(deployment.0.join("plugins.toml")).unwrap()).unwrap();
    // Keep the valid content digest but change the declaration used for planning.
    index["packages"][0]["manifest"]["version"] = toml::Value::String("2.0.0".into());
    fs::write(
        deployment.0.join("plugins.toml"),
        toml::to_string(&index).unwrap(),
    )
    .unwrap();
    let changed = PluginCollection::read(
        deployment.0.join("plugins.toml"),
        &CollectionLimits::default(),
    )
    .unwrap();
    let mut package = identity("counter");
    package.version = "2.0.0".parse().unwrap();
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let plan = kernel
        .assemble(
            AssemblyRequest::new(["counter"]).allow_start(InstanceCandidate::new(
                "counter",
                changed.package(&package).unwrap(),
            )),
        )
        .unwrap();
    let report = loading_failure(kernel.prepare_activation(plan).unwrap_err());
    assert_eq!(report.failures.len(), 1);
    assert!(
        matches!(&report.failures[0].error, ManagementError::Collection(CollectionError::ManifestMismatch(path)) if path == &deployment.0.join("counter/plugin.wasm"))
    );
    assert!(report.registered.is_empty());
    assert!(kernel.packages().is_empty());
    assert!(kernel.instances().is_empty());
    drop(collection);
}

#[test]
fn unload_after_preparation_invalidates_the_whole_old_batch_but_not_package_refs() {
    let deployment = Deployment::new("unload-prepared");
    let bytes = support::component("");
    for name in ["first", "second"] {
        deployment.package(name, &support::provider_manifest(name), &bytes);
    }
    let collection = deployment.publish(&["first", "second"]);
    let first_id = identity("first");
    let first = collection.package(&first_id).unwrap();
    let mut kernel = Kernel::new(Limits {
        max_artifacts: 2,
        ..Limits::default()
    })
    .unwrap();
    let plan = kernel
        .assemble(
            AssemblyRequest::new(["first", "second"])
                .allow_start(InstanceCandidate::new("first", first.clone()))
                .allow_start(InstanceCandidate::new(
                    "second",
                    collection.package(&identity("second")).unwrap(),
                )),
        )
        .unwrap();
    let obsolete = kernel.prepare_activation(plan).unwrap();
    let old = kernel.package(&first_id).unwrap().artifact();
    let reload = kernel
        .assemble(
            AssemblyRequest::new(["replacement"])
                .allow_start(InstanceCandidate::new("replacement", first)),
        )
        .unwrap();
    kernel.unload_artifact(old).unwrap();
    assert!(kernel.package(&first_id).is_none());
    assert_eq!(kernel.artifact_manifest(old), Err(Error::UnknownArtifact));

    let fresh = kernel.prepare_activation(reload).unwrap();
    assert_ne!(kernel.package(&first_id).unwrap().artifact(), old);
    let (_, stale, refreshed) = block_on(async {
        futures::join!(kernel.drive(), obsolete.wait(), fresh.wait())
    });
    assert_eq!(stale.unwrap_err(), Error::UnknownArtifact);
    let enabled = refreshed.unwrap();
    let id = enabled.instance("replacement").unwrap();
    assert_eq!(
        support::call(&mut kernel, id, "record", b"fresh").unwrap(),
        b"provider:1:fresh"
    );
    assert!(kernel.instances().iter().all(|entry| entry.id == id));
    assert!(block_on(kernel.stop_batch(&enabled)).is_success());
}

#[test]
fn raw_install_does_not_occupy_the_indexed_package_identity() {
    let deployment = Deployment::new("raw-install");
    let manifest = support::provider_manifest("counter");
    deployment.package("counter", &manifest, &support::component(""));
    let collection = deployment.publish(&["counter"]);
    let bytes = fs::read(deployment.0.join("counter/plugin.wasm")).unwrap();
    let mut restricted = manifest.clone();
    restricted.provides.clear();
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let raw = kernel.install(restricted.clone(), &bytes).unwrap();
    let enabled = execute(
        &mut kernel,
        AssemblyRequest::new(["counter"]).allow_start(InstanceCandidate::new(
            "counter",
            collection.package(&identity("counter")).unwrap(),
        )),
    );
    assert_ne!(
        kernel.package(&identity("counter")).unwrap().artifact(),
        raw
    );
    assert_eq!(kernel.artifact_manifest(raw).unwrap(), restricted);
    let registered = kernel.package(&identity("counter")).unwrap().artifact();
    kernel.unload_artifact(raw).unwrap();
    assert_eq!(
        kernel.package(&identity("counter")).unwrap().artifact(),
        registered
    );
    assert_eq!(
        support::call(
            &mut kernel,
            enabled.instance("counter").unwrap(),
            "record",
            b"indexed"
        )
        .unwrap(),
        b"provider:1:indexed"
    );
    assert!(block_on(kernel.stop_batch(&enabled)).is_success());
}

#[test]
fn directory_package_ref_defers_wasm_io_and_executes_without_collection_index() {
    let deployment = Deployment::new("dir-ref-lazy");
    deployment.package(
        "counter",
        &support::provider_manifest("counter"),
        &support::component(""),
    );
    deployment.package(
        "report",
        &support::consumer_manifest("report", false),
        &support::component("forward"),
    );
    let mut unused = support::provider_manifest("unused");
    unused.provides.clear();
    let unused_dir = deployment.0.join("unused");
    fs::create_dir_all(&unused_dir).unwrap();
    fs::write(
        unused_dir.join("plugin.toml"),
        toml::to_string(&unused).unwrap(),
    )
    .unwrap();

    let counter = PackageRef::read(deployment.0.join("counter")).unwrap();
    let report = PackageRef::read(deployment.0.join("report")).unwrap();
    let unused_ref = PackageRef::read(&unused_dir).unwrap();

    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let request = AssemblyRequest::new(["report"])
        .allow_start(InstanceCandidate::new("report", report))
        .allow_start(InstanceCandidate::new("counter", counter))
        .allow_start(InstanceCandidate::new("unused", unused_ref));
    let plan = kernel.assemble(request).unwrap();
    assert!(kernel.packages().is_empty());
    assert!(kernel.instances().is_empty());
    assert_eq!(plan.initialization_order(), ["counter", "report"]);

    let operation = kernel.prepare_activation(plan).unwrap();
    assert_eq!(kernel.packages().len(), 2);
    let enabled = block_on(support::wait(&mut kernel, operation)).unwrap();
    assert!(enabled.instance("unused").is_none());
    assert_eq!(
        support::call(
            &mut kernel,
            enabled.instance("report").unwrap(),
            "record",
            b"direct"
        )
        .unwrap(),
        b"provider:1:direct"
    );
    assert!(block_on(kernel.stop_batch(&enabled)).is_success());
}

#[test]
fn directory_package_ref_reports_missing_wasm_and_manifest_mismatch_on_prepare() {
    let deployment = Deployment::new("dir-ref-errors");
    let missing_manifest = support::provider_manifest("missing");
    let missing_dir = deployment.0.join("missing");
    fs::create_dir_all(&missing_dir).unwrap();
    fs::write(
        missing_dir.join("plugin.toml"),
        toml::to_string(&missing_manifest).unwrap(),
    )
    .unwrap();

    let mismatched_manifest = support::provider_manifest("mismatched");
    let mut embedded_manifest = mismatched_manifest.clone();
    embedded_manifest.version = "2.0.0".parse().unwrap();
    let mismatched_dir = deployment.0.join("mismatched");
    fs::create_dir_all(&mismatched_dir).unwrap();
    fs::write(
        mismatched_dir.join("plugin.toml"),
        toml::to_string(&mismatched_manifest).unwrap(),
    )
    .unwrap();
    fs::write(
        mismatched_dir.join("plugin.wasm"),
        support::component_with_manifest(
            &support::component(""),
            &toml::to_string(&embedded_manifest).unwrap(),
        ),
    )
    .unwrap();

    let missing_ref = PackageRef::read(&missing_dir).unwrap();
    let mismatched_ref = PackageRef::read(&mismatched_dir).unwrap();
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let plan = kernel
        .assemble(
            AssemblyRequest::new(["missing", "mismatched"])
                .allow_start(InstanceCandidate::new("missing", missing_ref))
                .allow_start(InstanceCandidate::new("mismatched", mismatched_ref)),
        )
        .unwrap();
    let report = loading_failure(kernel.prepare_activation(plan).unwrap_err());
    assert!(report.registered.is_empty());
    assert_eq!(report.failures.len(), 2);
    assert!(matches!(
        &report.failures[0].error,
        ManagementError::Io { path, .. } if path == &missing_dir.join("plugin.wasm")
    ));
    assert!(matches!(
        &report.failures[1].error,
        ManagementError::Collection(CollectionError::ManifestMismatch(path))
            if path == &mismatched_dir.join("plugin.wasm")
    ));
    assert!(kernel.packages().is_empty());
    assert!(kernel.instances().is_empty());
}

#[test]
fn directory_package_ref_rehashes_on_prepare_for_reuse_and_conflict() {
    let deployment = Deployment::new("dir-ref-rehash");
    let manifest = support::provider_manifest("counter");
    let manifest_text = toml::to_string(&manifest).unwrap();
    let base_component = support::component("");
    for directory in ["first", "second"] {
        deployment.package(directory, &manifest, &base_component);
    }
    let first_dir = deployment.0.join("first");
    let second_dir = deployment.0.join("second");
    let first_ref = PackageRef::read(&first_dir).unwrap();
    let second_ref = PackageRef::read(&second_dir).unwrap();

    let mut kernel = Kernel::new(Limits {
        max_artifacts: 1,
        ..Limits::default()
    })
    .unwrap();
    let id = identity("counter");
    let enabled = execute(
        &mut kernel,
        AssemblyRequest::new(["first"])
            .allow_start(InstanceCandidate::new("first", first_ref.clone())),
    );
    assert!(block_on(kernel.stop_batch(&enabled)).is_success());
    let artifact = kernel.package(&id).unwrap().artifact();

    // Same bytes in another directory reuse the compiled artifact within max_artifacts = 1.
    let enabled = execute(
        &mut kernel,
        AssemblyRequest::new(["second"]).allow_start(InstanceCandidate::new("second", second_ref)),
    );
    assert!(block_on(kernel.stop_batch(&enabled)).is_success());
    let registered = kernel.package(&id).unwrap();
    assert_eq!(registered.artifact(), artifact);
    assert_eq!(registered.directories(), [first_dir.clone(), second_dir]);

    // Replacing first/plugin.wasm with a different valid component carrying the exact
    // same embedded manifest must still be detected as PackageContentConflict.
    let different_component =
        support::component_with_manifest(&support::component("forward"), &manifest_text);
    fs::write(first_dir.join("plugin.wasm"), different_component).unwrap();
    let plan = kernel
        .assemble(
            AssemblyRequest::new(["changed"])
                .allow_start(InstanceCandidate::new("changed", first_ref)),
        )
        .unwrap();
    let report = loading_failure(kernel.prepare_activation(plan).unwrap_err());
    assert_eq!(report.failures.len(), 1);
    assert!(matches!(
        &report.failures[0].error,
        ManagementError::PackageContentConflict { package } if package == &id
    ));
    assert_eq!(kernel.package(&id).unwrap().artifact(), artifact);
}

#[test]
fn directory_package_ref_choices_are_local_non_persistent_and_require_directory_grant() {
    let deployment = Deployment::new("dir-ref-choice");
    let consumer_manifest = support::consumer_manifest("echo-consumer", false);
    let echo_manifest = support::provider_manifest("echo");
    let bytes = support::component("");
    deployment.package("consumer", &consumer_manifest, &bytes);
    deployment.package("echo-a", &echo_manifest, &bytes);
    deployment.package("echo-b", &echo_manifest, &bytes);

    let consumer_dir = deployment.0.join("consumer");
    let echo_a_dir = deployment.0.join("echo-a");
    let echo_b_dir = deployment.0.join("echo-b");
    let consumer = PackageRef::read(&consumer_dir).unwrap();
    let echo_a = PackageRef::read(&echo_a_dir).unwrap();
    let echo_b = PackageRef::read(&echo_b_dir).unwrap();

    // Unauthorized directory is rejected during assemble.
    let restricted = Kernel::with_policy(
        Limits::default(),
        BehaviorPolicy::default()
            .allow_package_directory(&consumer_dir)
            .allow_dependency_start(),
    )
    .unwrap();
    assert!(matches!(
        restricted.assemble(
            AssemblyRequest::new(["consumer"])
                .allow_start(InstanceCandidate::new("consumer", consumer.clone()))
                .allow_start(InstanceCandidate::new("echo-a", echo_a.clone())),
        ),
        Err(AssemblyError::Kernel(Error::BehaviorDenied { .. }))
    ));

    let kernel = Kernel::with_policy(
        Limits::default(),
        BehaviorPolicy::default()
            .allow_package_directory(&consumer_dir)
            .allow_package_directory(&echo_a_dir)
            .allow_package_directory(&echo_b_dir)
            .allow_dependency_start(),
    )
    .unwrap();
    let request = |b: PackageRef| {
        AssemblyRequest::new(["consumer"])
            .allow_start(InstanceCandidate::new("consumer", consumer.clone()))
            .allow_start(InstanceCandidate::new("echo-a", echo_a.clone()))
            .allow_start(InstanceCandidate::new("echo-b", b))
    };
    let AssemblyError::AmbiguousProviders(questions) =
        kernel.assemble(request(echo_b.clone())).unwrap_err()
    else {
        panic!("expected ambiguity between echo-a and echo-b");
    };
    let [question] = questions.as_slice() else {
        panic!("expected one ambiguity");
    };
    let choice = question.choose("echo-b").unwrap();
    assert!(choice.persistent_parts().is_none());

    // Re-planning with the same snapshot matches the local choice.
    let plan = kernel
        .assemble(request(echo_b).with_provider_choices([choice.clone()]))
        .unwrap();
    let spec = plan
        .starts()
        .iter()
        .find(|item| item.name == "consumer")
        .unwrap();
    assert_eq!(
        spec.bindings["dep"].target,
        BindingTarget::Batch("echo-b".into())
    );
    assert_eq!(spec.bindings["dep"].reason, BindingReason::ProviderChoice);

    // Re-reading a fresh snapshot invalidates the previous local choice.
    let fresh_echo_b = PackageRef::read(&echo_b_dir).unwrap();
    assert!(matches!(
        kernel.assemble(request(fresh_echo_b).with_provider_choices([choice])),
        Err(AssemblyError::AmbiguousProviders(_))
    ));
}
