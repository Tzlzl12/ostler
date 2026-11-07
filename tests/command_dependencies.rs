mod support;

use kernel::{BindingTarget, CommandDecl, Dependency, Error, InstanceId, Kernel, Limits};
use semver::Version;
use support::*;

fn call_at(
    kernel: &mut Kernel, instance: InstanceId, capability: &str, method: &str, payload: &[u8],
) -> kernel::Result<Vec<u8>> {
    let handle = kernel.capability(instance, capability)?;
    let operation = kernel.submit(&handle, method, payload.to_vec())?;
    futures::executor::block_on(wait(kernel, operation))
}

#[test]
fn one_command_calls_two_independently_bound_capabilities() {
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let first = kernel
        .install(provider_manifest("first"), &component(""))
        .unwrap();
    let mut second_manifest = provider_manifest("second");
    let second_capability = second_manifest.provides.remove("echo").unwrap();
    second_manifest
        .provides
        .insert("other-interface".into(), second_capability);
    let second = kernel.install(second_manifest, &component("")).unwrap();
    let mut caller_manifest = consumer_manifest("caller", false);
    caller_manifest.dependencies.insert(
        "other".into(),
        Dependency {
            id: "other-interface".into(),
            version: Version::new(1, 0, 0),
            optional: false,
        },
    );
    let mut report = caller_manifest.provides.remove("echo").unwrap();
    report.commands = [(
        "call-two".into(),
        CommandDecl {
            dependencies: vec!["dep".into(), "other".into()],
        },
    )]
    .into();
    caller_manifest.provides.insert("report".into(), report);
    let caller = kernel.install(caller_manifest, &component("")).unwrap();
    let ids = activate(
        &mut kernel,
        vec![
            spec("caller", caller)
                .bind("dep", BindingTarget::Batch("first".into()))
                .bind("other", BindingTarget::Batch("second".into())),
            spec("first", first),
            spec("second", second),
        ],
    )
    .unwrap();

    assert_eq!(
        call_at(&mut kernel, ids[0], "report", "call-two", b"both").unwrap(),
        b"provider:1:both|provider:1:both"
    );
    assert_eq!(call(&mut kernel, ids[1], "log", b"").unwrap(), b"both\n");
    assert_eq!(
        call_at(&mut kernel, ids[2], "other-interface", "log", b"").unwrap(),
        b"both\n"
    );
    assert_eq!(kernel.snapshot(ids[0]).unwrap().resource_handles, 0);
    for id in ids {
        stop(&mut kernel, id).unwrap();
    }
}

#[test]
fn two_local_slots_may_target_the_same_provider() {
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let provider = kernel
        .install(provider_manifest("provider"), &component(""))
        .unwrap();
    let mut manifest = consumer_manifest("caller", false);
    manifest
        .dependencies
        .insert("other".into(), manifest.dependencies["dep"].clone());
    manifest
        .provides
        .get_mut("echo")
        .unwrap()
        .commands
        .get_mut("call-two")
        .unwrap()
        .dependencies
        .push("other".into());
    let caller = kernel.install(manifest, &component("")).unwrap();
    let ids = activate(
        &mut kernel,
        vec![
            spec("caller", caller)
                .bind("dep", BindingTarget::Batch("provider".into()))
                .bind("other", BindingTarget::Batch("provider".into())),
            spec("provider", provider),
        ],
    )
    .unwrap();

    assert_eq!(
        call(&mut kernel, ids[0], "call-two", b"same").unwrap(),
        b"provider:1:same|provider:2:same"
    );
    assert_eq!(
        call(&mut kernel, ids[1], "log", b"").unwrap(),
        b"same\nsame\n"
    );
    for id in ids {
        stop(&mut kernel, id).unwrap();
    }
}

#[test]
fn several_commands_share_one_binding() {
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let provider = kernel
        .install(provider_manifest("provider"), &component(""))
        .unwrap();
    let manifest = consumer_manifest("caller", false);
    assert_eq!(manifest.dependencies.len(), 1);
    let caller = kernel.install(manifest, &component("forward")).unwrap();
    let ids = activate(
        &mut kernel,
        vec![
            spec("caller", caller).bind("dep", BindingTarget::Batch("provider".into())),
            spec("provider", provider),
        ],
    )
    .unwrap();
    assert_eq!(
        call(&mut kernel, ids[0], "run", b"first").unwrap(),
        b"provider:1:first"
    );
    assert_eq!(
        call(&mut kernel, ids[0], "record", b"second").unwrap(),
        b"provider:2:second"
    );
    assert_eq!(
        call(&mut kernel, ids[1], "log", b"").unwrap(),
        b"first\nsecond\n"
    );
    for id in ids {
        stop(&mut kernel, id).unwrap();
    }
}

#[test]
fn same_method_name_on_two_capabilities_has_distinct_permissions() {
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let provider = kernel
        .install(provider_manifest("provider"), &component(""))
        .unwrap();
    let mut manifest = consumer_manifest("caller", false);
    manifest
        .provides
        .insert("restricted".into(), fixture_capability("1.0.0", &[]));
    let caller = kernel.install(manifest, &component("")).unwrap();
    let ids = activate(
        &mut kernel,
        vec![
            spec("caller", caller).bind("dep", BindingTarget::Batch("provider".into())),
            spec("provider", provider),
        ],
    )
    .unwrap();
    assert_eq!(
        call_at(&mut kernel, ids[0], "restricted", "run", b"denied"),
        Err(Error::NotBound("dep".into()))
    );
    assert_eq!(
        call(&mut kernel, ids[1], "count", b"").unwrap(),
        0u32.to_le_bytes()
    );
    assert_eq!(
        call(&mut kernel, ids[0], "run", b"allowed").unwrap(),
        b"provider:1:allowed"
    );
    assert_eq!(kernel.snapshot(ids[0]).unwrap().resource_handles, 0);
    for id in ids {
        stop(&mut kernel, id).unwrap();
    }
}

#[test]
fn a_cached_lease_cannot_bypass_the_current_command() {
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let provider = kernel
        .install(provider_manifest("provider"), &component(""))
        .unwrap();
    let mut manifest = consumer_manifest("caller", false);
    manifest
        .provides
        .get_mut("echo")
        .unwrap()
        .commands
        .get_mut("use-held")
        .unwrap()
        .dependencies
        .clear();
    let caller = kernel.install(manifest, &component("")).unwrap();
    let ids = activate(
        &mut kernel,
        vec![
            spec("caller", caller).bind("dep", BindingTarget::Batch("provider".into())),
            spec("provider", provider),
        ],
    )
    .unwrap();
    assert_eq!(
        call(&mut kernel, ids[0], "hold", &[1]).unwrap(),
        1u32.to_le_bytes()
    );
    assert_eq!(
        call(&mut kernel, ids[0], "use-held", b"denied"),
        Err(Error::NotBound("dep".into()))
    );
    assert_eq!(kernel.snapshot(ids[0]).unwrap().resource_handles, 1);
    assert_eq!(call(&mut kernel, ids[1], "log", b"").unwrap(), b"");
    assert_eq!(
        call(&mut kernel, ids[0], "run", b"still-live").unwrap(),
        b"provider:1:still-live"
    );
    for id in ids {
        stop(&mut kernel, id).unwrap();
    }
}

#[test]
fn init_lease_is_rechecked_and_denied_resolve_allocates_no_resource() {
    let mut kernel = Kernel::new(Limits {
        max_resource_handles: 1,
        ..Limits::default()
    })
    .unwrap();
    let provider = kernel
        .install(provider_manifest("provider"), &component(""))
        .unwrap();
    let mut manifest = consumer_manifest("caller", false);
    manifest
        .provides
        .insert("restricted".into(), fixture_capability("1.0.0", &[]));
    let caller = kernel.install(manifest, &component("init-hold")).unwrap();
    let ids = activate(
        &mut kernel,
        vec![
            spec("caller", caller).bind("dep", BindingTarget::Batch("provider".into())),
            spec("provider", provider),
        ],
    )
    .unwrap();
    assert_eq!(kernel.snapshot(ids[0]).unwrap().resource_handles, 1);
    // The table is full. A forbidden resolve must be denied before allocating,
    // rather than failing with ResourceLimit or treating the binding as absent.
    assert_eq!(
        call_at(&mut kernel, ids[0], "restricted", "resolve-alias", b"dep").unwrap(),
        b"not-bound:dep"
    );
    assert_eq!(
        call_at(&mut kernel, ids[0], "restricted", "use-held", b"denied"),
        Err(Error::NotBound("dep".into()))
    );
    assert_eq!(kernel.snapshot(ids[0]).unwrap().resource_handles, 1);
    assert_eq!(call(&mut kernel, ids[1], "log", b"").unwrap(), b"");
    // The same held lease remains usable by an allowed capability/command.
    assert_eq!(
        call(&mut kernel, ids[0], "use-held", b"allowed").unwrap(),
        b"provider:1:allowed"
    );
    assert_eq!(kernel.snapshot(ids[0]).unwrap().resource_handles, 1);
    for id in ids {
        stop(&mut kernel, id).unwrap();
    }
}

#[test]
fn empty_command_table_is_not_a_legacy_allow_all() {
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let mut manifest = provider_manifest("empty");
    manifest.provides.get_mut("echo").unwrap().commands.clear();
    let artifact = kernel.install(manifest, &component("")).unwrap();
    let id = activate(&mut kernel, vec![spec("empty", artifact)]).unwrap()[0];
    assert_eq!(
        call(&mut kernel, id, "record", b"not-admitted"),
        Err(Error::UnknownCommand {
            capability: "echo".into(),
            method: "record".into(),
        })
    );
    let snapshot = kernel.snapshot(id).unwrap();
    assert_eq!(snapshot.queued, 0);
    assert!(!snapshot.in_flight);
    assert_eq!(snapshot.resource_handles, 0);
    stop(&mut kernel, id).unwrap();
}

#[test]
fn nested_calls_also_reject_undeclared_provider_methods() {
    let mut kernel = Kernel::new(Limits::default()).unwrap();
    let mut manifest = provider_manifest("provider");
    manifest
        .provides
        .get_mut("echo")
        .unwrap()
        .commands
        .remove("record");
    let provider = kernel.install(manifest, &component("")).unwrap();
    let caller = kernel
        .install(consumer_manifest("caller", false), &component(""))
        .unwrap();
    let ids = activate(
        &mut kernel,
        vec![
            spec("caller", caller).bind("dep", BindingTarget::Batch("provider".into())),
            spec("provider", provider),
        ],
    )
    .unwrap();
    assert!(matches!(
        call(&mut kernel, ids[0], "run", b"not-admitted"),
        Err(Error::Runtime(message)) if message.contains("unknown command")
    ));
    assert_eq!(call(&mut kernel, ids[1], "log", b"").unwrap(), b"");
    assert_eq!(kernel.snapshot(ids[0]).unwrap().resource_handles, 0);
    for id in ids {
        stop(&mut kernel, id).unwrap();
    }
}
