mod support;

use std::{fs, path::PathBuf};

use futures::executor::block_on;
use ostler::{
    AssemblyError, AssemblyRequest, BehaviorPolicy, BindingTarget, CancelResult, CollectionError,
    CollectionLimits, Error, InstanceCandidate, Kernel, Limits, ManagementError, Manifest,
    PackageId, PluginCollection, build_collection_index,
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
