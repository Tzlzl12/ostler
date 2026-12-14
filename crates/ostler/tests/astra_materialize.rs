//! Astra 11, joint 12. Both paths use componentized SDK Guests.
#![cfg(feature = "assembly")]

#[path = "astra_sdk/build.rs"]
mod build;
#[path = "astra_materialize/existing.rs"]
mod existing;

use futures::future::BoxFuture;
use ostler::{
    CapabilityId, CompilationLimits, CompileError, Component, ComponentInfo, ContractLimits,
    Engine, EngineConfig, assembly::*, runtime::*,
};
use ostler_build::{BuildOptions, componentize};
use std::{
    future::pending,
    ptr,
    sync::{Arc, LazyLock},
    task::{Context, Waker},
    time::Instant,
};

fn guest(name: &str) -> Vec<u8> {
    componentize(&build::guest(name), &BuildOptions::default()).unwrap()
}
static PROVIDER: LazyLock<Vec<u8>> = LazyLock::new(|| {
    build::build_guests();
    guest("provider")
});
static CONSUMER: LazyLock<Vec<u8>> = LazyLock::new(|| {
    LazyLock::force(&PROVIDER);
    guest("consumer")
});
static ENGINE: LazyLock<Engine> = LazyLock::new(|| Engine::new().unwrap());
static STORE: LazyLock<Component> = LazyLock::new(|| ENGINE.compile(&PROVIDER).unwrap());
static CLIENT: LazyLock<Component> = LazyLock::new(|| ENGINE.compile(&CONSUMER).unwrap());

struct Frozen(Instant);
impl Clock for Frozen {
    fn now(&self) -> Instant {
        self.0
    }
    fn sleep_until(&self, _: Instant) -> BoxFuture<'static, ()> {
        Box::pin(pending())
    }
}

struct Pump(BoxFuture<'static, DriverOutcome>);
fn domain(engine: &Engine) -> (Runtime, Pump) {
    let config = RuntimeConfig::new(Arc::new(Frozen(Instant::now())));
    let (rt, driver) = engine.runtime(config).unwrap();
    (rt, Pump(Box::pin(driver.run())))
}
impl Pump {
    fn run<F: Future>(&mut self, request: F) -> F::Output {
        let mut request = std::pin::pin!(request);
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..10_000 {
            if let std::task::Poll::Ready(output) = request.as_mut().poll(&mut cx) {
                return output;
            }
            assert!(self.0.as_mut().poll(&mut cx).is_pending());
        }
        panic!("request stalled")
    }
    fn finish(mut self, rt: Runtime) {
        drop(rt);
        for _ in 0..10_000 {
            if let std::task::Poll::Ready(report) = self
                .0
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
            {
                assert!(report.unwrap().is_clean());
                return;
            }
        }
        panic!("a non-control value kept the domain alive")
    }
}

fn key(name: &str) -> BatchKey {
    BatchKey::new(name).unwrap()
}
fn label() -> Label {
    Label::new("shared").unwrap()
}
fn compiled<'a>(name: &str, component: &'a Component) -> CompiledCandidate<'a> {
    CompiledCandidate {
        key: key(name),
        label: Some(label()),
        component,
        directives: vec![],
    }
}
fn candidate(name: &str, info: &ComponentInfo) -> Candidate {
    Candidate {
        key: key(name),
        label: Some(label()),
        info: info.clone(),
        directives: vec![],
    }
}
fn contents(component: &Component) -> ([u8; 32], Component) {
    (*component.info().digest(), component.clone())
}
fn plan(
    info: &ComponentInfo, existing: Vec<InstanceSnapshot>,
) -> Result<AssemblyPlan, AssemblyError> {
    resolve(
        AssemblyRequest {
            candidates: vec![candidate("root", info)],
            roots: vec![key("root")],
            existing,
        },
        &PlanningLimits::default(),
    )
}
fn spec<'a>(batch: &'a ActivationBatch, name: &str) -> &'a InstanceSpec {
    batch.members().find(|(k, _)| k.as_str() == name).unwrap().1
}
fn store() -> CapabilityId {
    CapabilityId::new(&ContractLimits::default(), "store", "1.0.0+one").unwrap()
}

// AS-T30/31. Even two live permits would not detect swapping distinct
// same-content objects between keys. Check each prepared allocation as well.
#[test]
fn compiled_identity_follows_the_key_even_when_the_digests_match() {
    let engine = Engine::with_config(EngineConfig {
        compilation: CompilationLimits {
            max_compiled_components: 3,
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    let a = engine.compile(&PROVIDER).unwrap();
    let b = engine.compile(&PROVIDER).unwrap();
    let unused = engine.compile(&PROVIDER).unwrap();
    assert_eq!(a.info(), b.info());
    assert!(!ptr::eq(a.info(), b.info()));
    let batch = resolve_compiled(
        CompiledAssemblyRequest {
            candidates: vec![
                compiled("unused", &unused),
                compiled("b", &b),
                compiled("a", &a),
                compiled("shared", &a),
            ],
            roots: vec![key("a"), key("b"), key("shared")],
            existing: vec![],
        },
        None,
        &PlanningLimits::default(),
    )
    .unwrap();
    assert_eq!(batch.len(), 3);
    for (name, original) in [("a", &a), ("shared", &a), ("b", &b)] {
        assert!(
            ptr::eq(spec(&batch, name).component().info(), original.info()),
            "{name}"
        );
    }
    drop((unused, a, b));
    let free = engine.compile(&PROVIDER).unwrap();
    assert!(matches!(
        engine.compile(&PROVIDER),
        Err(CompileError::ObjectLimit)
    ));
    drop(batch);
    let _a = engine.compile(&PROVIDER).unwrap();
    let _b = engine.compile(&PROVIDER).unwrap();
    drop(free);
}

// AS-T32/35/36/38/39/40/49. Validate unused rows as well.
#[test]
fn every_mapping_row_and_unselected_compiled_candidate_is_checked() {
    let limits = PlanningLimits::default();
    let foreign = Engine::new().unwrap().compile(&CONSUMER).unwrap();
    assert!(matches!(
        resolve_compiled(
            CompiledAssemblyRequest {
                candidates: vec![compiled("root", &STORE), compiled("unused", &foreign)],
                roots: vec![key("root")],
                existing: vec![],
            },
            None,
            &limits
        ),
        Err(AssemblyError::WrongEngine)
    ));
    let plan = plan(STORE.info(), vec![]).unwrap();
    for rows in [vec![], vec![contents(&CLIENT)]] {
        assert!(matches!(
            plan.materialize(&rows, None, &limits),
            Err(MaterializeError::MissingComponent { key: missing }) if missing == key("root")
        ));
    }
    assert!(matches!(
        plan.materialize(&[contents(&STORE), contents(&foreign)], None, &limits),
        Err(MaterializeError::WrongEngine)
    ));
    for rows in [
        vec![(*STORE.info().digest(), CLIENT.clone())],
        vec![contents(&STORE), ([0; 32], CLIENT.clone())],
        vec![contents(&STORE), contents(&CLIENT), contents(&CLIENT)],
    ] {
        assert!(matches!(
            plan.materialize(&rows, None, &limits),
            Err(MaterializeError::InvalidInput { .. })
        ));
    }
    let rows = [contents(&STORE), contents(&CLIENT)];
    let tight = PlanningLimits {
        max_candidates: 1,
        ..Default::default()
    };
    assert!(plan.materialize(&rows[..1], None, &tight).is_ok());
    assert!(matches!(
        plan.materialize(&rows, None, &tight),
        Err(MaterializeError::LimitExceeded { .. })
    ));
    let batch = plan.materialize(&rows, None, &limits).unwrap();
    assert_eq!(batch.len(), 1);
    assert!(ptr::eq(
        spec(&batch, "root").component().info(),
        STORE.info()
    ));
    let (rt, mut pump) = domain(&ENGINE);
    let group = pump.run(rt.start_batch(batch)).unwrap();
    assert_eq!(pump.run(group.stop()).unwrap().terminated.len(), 1);
    pump.finish(rt);
}

// AS-T34/49/50. Change one custom-section byte, preserving size and descriptor.
#[test]
fn rereading_the_same_path_cannot_substitute_different_content() {
    let engine = Engine::with_config(EngineConfig {
        compilation: CompilationLimits {
            max_compiled_components: 1,
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("reread.wasm");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut bytes = PROVIDER.clone();
    bytes.extend_from_slice(&[0, 2, 1, b'x']);
    std::fs::write(&path, &bytes).unwrap();
    drop(bytes);
    let original = engine.inspect(&std::fs::read(&path).unwrap()).unwrap();
    let plan = plan(&original, vec![]).unwrap();
    assert_eq!(plan.runtime(), None);
    let mut bytes = std::fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() = b'y';
    std::fs::write(&path, bytes).unwrap();
    let changed = engine.compile(&std::fs::read(&path).unwrap()).unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(changed.info().descriptor(), original.descriptor());
    assert_ne!(changed.info().digest(), original.digest());
    assert_eq!(changed.info().source_size(), original.source_size());
    let limits = PlanningLimits::default();
    assert!(
        plan.materialize(&[contents(&changed)], None, &limits)
            .is_err()
    );
    assert!(
        plan.materialize(&[(*original.digest(), changed)], None, &limits)
            .is_err()
    );
    let mut restored = PROVIDER.clone();
    restored.extend_from_slice(&[0, 2, 1, b'x']);
    let selected = engine.compile(&restored).unwrap();
    // The first member is present. A later missing row must drop the
    // partially built batch and leave the host's only permit usable.
    let partial = resolve(
        AssemblyRequest {
            candidates: vec![
                candidate("backend", selected.info()),
                candidate("client", CLIENT.info()),
            ],
            roots: vec![key("client")],
            existing: vec![],
        },
        &limits,
    )
    .unwrap();
    assert!(matches!(
        partial.materialize(&[contents(&selected)], None, &limits),
        Err(MaterializeError::MissingComponent { key: missing }) if missing == key("client")
    ));
    let retained = partial.clone();
    drop(partial);
    let batch = plan
        .materialize(&[contents(&selected)], None, &limits)
        .unwrap();
    drop(selected);
    drop(plan);
    assert!(matches!(
        engine.compile(&PROVIDER),
        Err(CompileError::ObjectLimit)
    ));
    drop(batch);
    let again = engine.compile(&restored).unwrap();
    assert_eq!(retained.members()[0].expected(), again.info());
}

// AS-T33/45/51/54. The host permits exactly two edges, even though both
// stores export the same full capability. Check the actual batch before use.
#[test]
fn host_approves_actual_edges_on_both_paths_and_stores_are_independent() {
    let limits = PlanningLimits::default();
    let directives = || {
        ["rw", "ro"]
            .map(|alias| {
                (
                    alias.into(),
                    BindingDirective::Bind(BindingTarget::New(key("left"))),
                )
            })
            .to_vec()
    };
    let roots = || vec![key("client"), key("right")];
    let request = || AssemblyRequest {
        candidates: vec![
            candidate("right", STORE.info()),
            candidate("left", STORE.info()),
            candidate("client", CLIENT.info()),
        ],
        roots: roots(),
        existing: vec![],
    };
    let direct = || CompiledAssemblyRequest {
        candidates: vec![
            compiled("right", &STORE),
            compiled("left", &STORE),
            compiled("client", &CLIENT),
        ],
        roots: roots(),
        existing: vec![],
    };
    assert!(matches!(
        resolve(request(), &limits),
        Err(AssemblyError::AmbiguousProviders { .. })
    ));
    assert!(matches!(
        resolve_compiled(direct(), None, &limits),
        Err(AssemblyError::AmbiguousProviders { .. })
    ));
    let mut request = request();
    request.candidates[2].directives = directives();
    let plan = resolve(request, &limits).unwrap();
    let mut direct = direct();
    direct.candidates[2].directives = directives();
    let target = BindingTarget::New(key("left"));
    let (rt, mut pump) = domain(&ENGINE);
    for batch in [
        plan.materialize(&[contents(&CLIENT), contents(&STORE)], None, &limits)
            .unwrap(),
        resolve_compiled(direct, None, &limits).unwrap(),
    ] {
        assert_eq!(batch.len(), 3);
        for name in ["left", "right", "client"] {
            let actual = spec(&batch, name);
            let planned = plan
                .members()
                .iter()
                .find(|m| m.key() == &key(name))
                .unwrap();
            assert_eq!(actual.label(), Some(&label()));
            assert_eq!(actual.label(), planned.label());
            assert_eq!(actual.component().info(), planned.expected());
            let approved = if name == "client" {
                vec![("ro", &target), ("rw", &target)]
            } else {
                vec![]
            };
            assert_eq!(actual.bindings().collect::<Vec<_>>(), approved);
            assert_eq!(
                planned
                    .bindings()
                    .iter()
                    .map(|(a, t)| (a.as_ref(), t))
                    .collect::<Vec<_>>(),
                approved
            );
        }
        let group = pump.run(rt.start_batch(batch)).unwrap();
        let probe =
            CapabilityId::new(&ContractLimits::default(), "probe", "1.0.0-rc.1+guest").unwrap();
        let client = group.instance(&key("client")).unwrap();
        assert_eq!(
            pump.run(client.call(&probe, "exercise", b"[17]".to_vec()))
                .unwrap(),
            b"17"
        );
        for (name, expected) in [("left", "17"), ("right", "0")] {
            let member = group.instance(&key(name)).unwrap();
            assert_eq!(
                pump.run(member.call(&store(), "read-key", br#"["current"]"#.to_vec()))
                    .unwrap(),
                expected.as_bytes()
            );
        }
        assert_eq!(pump.run(group.stop()).unwrap().terminated.len(), 3);
        assert!(pump.run(rt.snapshot()).unwrap().instances.is_empty());
    }
    pump.finish(rt);
}

// AS-T40. A single import is counted once per input, independently of the
// work and logical bytes charged to construct the resulting batch.
#[test]
fn exact_import_budget_survives_both_materialization_paths() {
    use wasm_encoder::{ComponentSection, CustomSection};
    LazyLock::force(&PROVIDER);
    let mut bytes = wit_component::ComponentEncoder::default()
        .module(&build::guest("provider"))
        .unwrap()
        .encode()
        .unwrap();
    let contract = br#"{"schema":1,"exports":[],"imports":[{"alias":"opt","name":"store","version":"1.0.0","methods":["read"],"requirement":"optional"}]}"#;
    CustomSection {
        name: "ostler.contract".into(),
        data: contract.as_slice().into(),
    }
    .append_to_component(&mut bytes);
    let component = ENGINE.compile(&bytes).unwrap();
    let limits = PlanningLimits {
        max_imports: 1,
        ..Default::default()
    };
    let plan = resolve(
        AssemblyRequest {
            candidates: vec![candidate("root", component.info())],
            existing: vec![],
            roots: vec![key("root")],
        },
        &limits,
    )
    .unwrap();
    let pure = plan.materialize(&[contents(&component)], None, &limits);
    let compiled = resolve_compiled(
        CompiledAssemblyRequest {
            candidates: vec![compiled("root", &component)],
            existing: vec![],
            roots: vec![key("root")],
        },
        None,
        &limits,
    );
    assert!(pure.is_ok() && compiled.is_ok(), "{pure:?} {compiled:?}");
    for batch in [pure.unwrap(), compiled.unwrap()] {
        assert_eq!(spec(&batch, "root").bindings().len(), 0);
    }
}

// AS-T35/48. The missing-member diagnostic cannot retain even the four
// bytes of "root" under a one-byte cap.
#[test]
fn missing_material_respects_diagnostic_budget() {
    let plan = plan(STORE.info(), vec![]).unwrap();
    for limits in [
        PlanningLimits {
            max_diagnostic_bytes: 1,
            ..Default::default()
        },
        PlanningLimits {
            max_diagnostics: 0,
            ..Default::default()
        },
    ] {
        let result = plan.materialize(&[], None, &limits);
        assert!(
            matches!(result, Err(MaterializeError::LimitExceeded { .. })),
            "{result:?}"
        );
    }
}
